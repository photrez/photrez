//! Layer drag across documents and file drops into a document.
//!
//! Cross-document layer drag and OS file drop: a layer dragged from the Layers
//! panel lands on a tab, the panel, the canvas, or the empty workspace; a file
//! dropped on a document becomes a new raster layer: a tab or panel drop centers
//! the layer in the target document, a canvas drop centers it on the cursor,
//! and multiple files fan out by [`CASCADE_OFFSET_PX`]. ALT moves instead of
//! copying. All guards keep the same messages as the drop path's own wording,
//! and toasts read the same thing.

use std::path::PathBuf;

use gpui_kit::Context;
use photrez_core::document::content::{LayerType, PtzLayer, Transform2D};
use photrez_core::protocol::Command;

use super::App;
use super::layers::ApplyFailure;
use crate::state::{NewDocBackground, ToastSeverity};

/// The document's layer ceiling.
pub(crate) const MAX_LAYERS: usize = 200;
/// Offset each further layer in a multi-file fan-out gets.
pub(crate) const CASCADE_OFFSET_PX: f64 = 24.0;
/// Ceiling on simultaneously open documents.
pub(crate) const MAX_DOCUMENTS: usize = 16;

/// Minimum screen-pixel travel squared before a passive drag promotes off-canvas.
const CANVAS_CROSS_DOC_SLOP_SQ: f32 = 9.0;

#[derive(Clone, Debug)]
pub(crate) struct ActiveTextDraft {
    pub layer_id: String,
    pub data: photrez_core::document::layer_params::TextData,
    pub preview: (u32, u32),
}

#[derive(Clone, Debug)]
pub(crate) struct CanvasCrossDocCandidate {
    pub source_doc_id: String,
    pub core_ids: Vec<String>,
    pub start_screen: (f32, f32),
}

#[derive(Clone, Debug)]
pub(crate) struct CanvasCrossDocDrag {
    pub source_doc_id: String,
    pub core_ids: Vec<String>,
    pub switched_to_target: bool,
    pub hover_doc_point: Option<(f64, f64)>,
    pub preview_size: (f64, f64),
    pub shift_held: bool,
    pub text_draft: Option<ActiveTextDraft>,
}

/// Layer drag payload carrying canonical layer ids in stack order plus UI row fallback.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct LayerDragPayload {
    pub source_doc_id: String,
    /// Empty for an unprojected demo row: only a same-document UI reorder.
    pub core_ids: Vec<String>,
    pub row_id: u64,
}

impl LayerDragPayload {
    pub(crate) fn primary_core_id(&self) -> Option<&str> {
        self.core_ids.first().map(String::as_str)
    }
}

/// Where a layer drag landed.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum LayerDropTarget {
    /// Canvas drop: the layer is centered on this document-space point.
    Canvas { doc_id: String, at: (f64, f64) },
    /// Tab drop: the layer is centered in that document.
    Tab { doc_id: String },
    /// Layers-panel drop: centered in the active document.
    Panel { doc_id: String },
    /// Empty workspace: seed a new document from the layer.
    NewDocument,
}

/// Which side of the target row a dropped layer should land on. The Layers
/// panel tracks the pointer against the row's midline: the top half asks for
/// `Above`, the bottom half for `Below`. Dropping `Below` the pinned
/// Background row is clamped to `Above` by the caller, matching the drag-over
/// clamp in the 0.1 build's panel; the core engine re-seats the Background at
/// the bottom of the stack regardless.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum InsertPosition {
    Above,
    Below,
}

/// Resolve a row drop to the post-removal index, clamping a Below drop under the pinned Background above it.
pub(crate) fn resolve_row_drop(
    source_index: usize,
    target_index: usize,
    position: InsertPosition,
    clamp_above: bool,
    length: usize,
) -> (InsertPosition, usize) {
    let position = if clamp_above && matches!(position, InsertPosition::Below) {
        InsertPosition::Above
    } else {
        position
    };
    let to_index = if source_index < target_index {
        match position {
            InsertPosition::Above => target_index - 1,
            InsertPosition::Below => target_index,
        }
    } else if source_index > target_index {
        match position {
            InsertPosition::Above => target_index,
            InsertPosition::Below => (target_index + 1).min(length.saturating_sub(1)),
        }
    } else {
        match position {
            InsertPosition::Above => source_index,
            InsertPosition::Below => (source_index + 1).min(length.saturating_sub(1)),
        }
    };
    (position, to_index)
}

impl App {
    pub(crate) fn has_canvas_cross_doc_drag(&self) -> bool {
        self.canvas_cross_doc_drag.is_some()
    }

    pub(crate) fn tab_at_point(
        &self,
        position: gpui_kit::Point<gpui_kit::Pixels>,
        cx: &Context<Self>,
    ) -> Option<String> {
        let state = self.state.read(cx);
        let strip_bounds = state.bounds.tab_strip.get();
        let tab_bounds = state.bounds.document_tabs.borrow();
        crate::views::document_tabs::tab_at_point(position, strip_bounds, &tab_bounds)
    }

    pub(crate) fn arm_canvas_cross_doc_candidate(
        &mut self,
        core_ids: Vec<String>,
        start_screen: (f32, f32),
    ) {
        if core_ids.is_empty() {
            return;
        }
        let Ok(source_doc_id) = self.active_doc_id() else {
            return;
        };
        self.canvas_cross_doc_candidate = Some(CanvasCrossDocCandidate {
            source_doc_id,
            core_ids,
            start_screen,
        });
    }

    fn capture_active_text_draft(
        &self,
        source_doc_id: &str,
        cx: &Context<Self>,
    ) -> Option<ActiveTextDraft> {
        if self.active_doc_id().ok().as_deref() != Some(source_doc_id) {
            return None;
        }
        self.state.read(cx).text_edit.as_ref().and_then(|session| {
            if session.content.trim().is_empty() {
                return None;
            }
            let mut data = session.data.clone();
            data.content = session.content.clone();
            Some(ActiveTextDraft {
                layer_id: session.layer_id.clone(),
                data,
                preview: session.preview,
            })
        })
    }

    fn start_canvas_cross_doc_drag(
        &mut self,
        source_doc_id: String,
        core_ids: Vec<String>,
        target_tab_id: &str,
        shift_held: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let text_draft = self.capture_active_text_draft(&source_doc_id, cx);
        let Ok(source_layers) =
            self.doc_layers_in_stack_order(&source_doc_id, &core_ids, text_draft.as_ref())
        else {
            return false;
        };
        if source_layers.is_empty() {
            return false;
        }
        let (_, _, width, height) = layers_union_aabb(&source_layers);
        self.stop_edge_scroll();
        self.canvas_cross_doc_candidate = None;
        self.canvas_cross_doc_drag = Some(CanvasCrossDocDrag {
            source_doc_id,
            core_ids,
            switched_to_target: false,
            hover_doc_point: None,
            preview_size: (width.max(1.0), height.max(1.0)),
            shift_held,
            text_draft,
        });
        self.state
            .update(cx, |state, _| state.layer_drag_active = true);
        self.tab_hover_drag(&true, target_tab_id, cx);
        cx.notify();
        true
    }

    pub(crate) fn maybe_promote_canvas_cross_doc_drag(
        &mut self,
        position: gpui_kit::Point<gpui_kit::Pixels>,
        shift_held: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(target_tab) = self.tab_at_point(position, cx) else {
            return false;
        };
        if let Some(drag) = self.group_transform_drag.as_ref() {
            if drag.mode != super::transform_move::TransformMode::Move {
                return false;
            }
            let Ok(source_doc_id) = self.active_doc_id() else {
                return false;
            };
            if target_tab == source_doc_id {
                return false;
            }
            let mut core_ids = self.selected_core_ids(cx);
            if core_ids.is_empty() {
                core_ids = drag
                    .members
                    .iter()
                    .map(|member| member.id.clone())
                    .collect();
            }
            self.cancel_transform_drag(cx);
            return self.start_canvas_cross_doc_drag(
                source_doc_id,
                core_ids,
                &target_tab,
                shift_held,
                cx,
            );
        }
        if let Some(drag) = self.transform_drag.as_ref() {
            if drag.mode != super::transform_move::TransformMode::Move {
                return false;
            }
            let Ok(source_doc_id) = self.active_doc_id() else {
                return false;
            };
            if target_tab == source_doc_id {
                return false;
            }
            let core_ids = vec![drag.layer_id.clone()];
            self.cancel_transform_drag(cx);
            return self.start_canvas_cross_doc_drag(
                source_doc_id,
                core_ids,
                &target_tab,
                shift_held,
                cx,
            );
        }
        if let Some(candidate) = self.canvas_cross_doc_candidate.as_ref() {
            if target_tab == candidate.source_doc_id {
                return false;
            }
            let dx = f32::from(position.x) - candidate.start_screen.0;
            let dy = f32::from(position.y) - candidate.start_screen.1;
            if dx * dx + dy * dy < CANVAS_CROSS_DOC_SLOP_SQ {
                return false;
            }
            let source_doc_id = candidate.source_doc_id.clone();
            let core_ids = candidate.core_ids.clone();
            self.cancel_move_marquee(cx);
            return self.start_canvas_cross_doc_drag(
                source_doc_id,
                core_ids,
                &target_tab,
                shift_held,
                cx,
            );
        }
        false
    }

    pub(crate) fn update_canvas_cross_doc_drag(
        &mut self,
        position: gpui_kit::Point<gpui_kit::Pixels>,
        bounds: &std::rc::Rc<std::cell::Cell<Option<gpui_kit::Bounds<gpui_kit::Pixels>>>>,
        shift_held: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(source_doc_id) = self
            .canvas_cross_doc_drag
            .as_ref()
            .map(|drag| drag.source_doc_id.clone())
        else {
            return false;
        };
        self.stop_edge_scroll();
        if let Some(drag) = self.canvas_cross_doc_drag.as_mut() {
            drag.shift_held = shift_held;
        }
        if let Some(tab_id) = self.tab_at_point(position, cx) {
            if let Some(drag) = self.canvas_cross_doc_drag.as_mut() {
                drag.hover_doc_point = None;
            }
            if tab_id != source_doc_id {
                self.tab_hover_drag(&true, &tab_id, cx);
            } else if let Some(prev_tab) = self.state.read(cx).layer_drag_hover_tab.clone() {
                self.tab_hover_drag(&false, &prev_tab, cx);
            } else {
                self.cancel_tab_hover_switch(cx);
            }
            cx.notify();
            return true;
        }
        if let Some(prev_tab) = self.state.read(cx).layer_drag_hover_tab.clone() {
            self.tab_hover_drag(&false, &prev_tab, cx);
        } else {
            self.cancel_tab_hover_switch(cx);
        }
        // Read live target canvas dimensions so a mid-drag switch never uses stale closure sizes.
        let hover_point = self
            .active_document
            .as_ref()
            .filter(|doc| doc.doc_id != source_doc_id)
            .filter(|_| {
                bounds
                    .get()
                    .is_some_and(|surface| surface.contains(&position))
            })
            .and_then(|doc| {
                super::canvas_doc_coords_free(
                    position,
                    bounds,
                    doc.canvas.dimensions(),
                    self.active_camera(),
                )
            });
        if let Some(drag) = self.canvas_cross_doc_drag.as_mut() {
            drag.hover_doc_point = hover_point;
        }
        cx.notify();
        true
    }

    pub(crate) fn finish_canvas_cross_doc_drag(
        &mut self,
        position: gpui_kit::Point<gpui_kit::Pixels>,
        bounds: &std::rc::Rc<std::cell::Cell<Option<gpui_kit::Bounds<gpui_kit::Pixels>>>>,
        shift_held: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        self.canvas_cross_doc_candidate = None;
        let Some(drag) = self.canvas_cross_doc_drag.take() else {
            return false;
        };
        self.clear_layer_drag_and_hover(cx);
        if let Some(target_doc_id) = self
            .tab_at_point(position, cx)
            .filter(|doc_id| doc_id != &drag.source_doc_id)
        {
            self.apply_canvas_cross_doc_drop(
                &drag,
                LayerDropTarget::Tab {
                    doc_id: target_doc_id,
                },
                cx,
            );
            return true;
        }
        if let Some(active_doc_id) = self
            .active_document
            .as_ref()
            .filter(|doc| doc.doc_id != drag.source_doc_id)
            .map(|doc| doc.doc_id.clone())
            && bounds
                .get()
                .is_some_and(|surface| surface.contains(&position))
        {
            let target = if shift_held {
                LayerDropTarget::Tab {
                    doc_id: active_doc_id,
                }
            } else if let Some(doc_size) = self
                .active_document
                .as_ref()
                .map(|doc| doc.canvas.dimensions())
                && let Some(at) =
                    super::canvas_doc_coords_free(position, bounds, doc_size, self.active_camera())
            {
                LayerDropTarget::Canvas {
                    doc_id: active_doc_id,
                    at,
                }
            } else {
                LayerDropTarget::Tab {
                    doc_id: active_doc_id,
                }
            };
            self.apply_canvas_cross_doc_drop(&drag, target, cx);
            return true;
        }
        cx.notify();
        true
    }

    pub(crate) fn cancel_canvas_cross_doc_drag(&mut self, cx: &mut Context<Self>) -> bool {
        self.canvas_cross_doc_candidate = None;
        if self.canvas_cross_doc_drag.take().is_none() {
            return false;
        }
        self.clear_layer_drag_and_hover(cx);
        cx.notify();
        true
    }

    pub(crate) fn cross_doc_drop_preview_rect(&self) -> Option<(f64, f64, f64, f64)> {
        let drag = self.canvas_cross_doc_drag.as_ref()?;
        let active_doc = self.active_document.as_ref()?;
        if active_doc.doc_id == drag.source_doc_id {
            return None;
        }
        let at = drag.hover_doc_point?;
        let (doc_w, doc_h) = self.active_document_size().ok()?;
        let (box_w, box_h) = drag.preview_size;
        if drag.shift_held {
            Some((
                ((doc_w - box_w) / 2.0).max(0.0),
                ((doc_h - box_h) / 2.0).max(0.0),
                box_w,
                box_h,
            ))
        } else {
            Some((at.0 - box_w / 2.0, at.1 - box_h / 2.0, box_w, box_h))
        }
    }

    fn apply_canvas_cross_doc_drop(
        &mut self,
        drag: &CanvasCrossDocDrag,
        target: LayerDropTarget,
        cx: &mut Context<Self>,
    ) {
        let payload = LayerDragPayload {
            source_doc_id: drag.source_doc_id.clone(),
            core_ids: drag.core_ids.clone(),
            row_id: 0,
        };
        match self.layer_drag_with_draft(&payload, target, false, drag.text_draft.as_ref(), cx) {
            Ok(()) => self.set_status_error(None, cx),
            Err(message) => self.show_toast(message, ToastSeverity::Error, cx),
        }
    }

    /// Production entry point: run the drop and surface guard failures the way
    /// the drop path does (error toast), clearing the status bar on success.
    pub(crate) fn apply_layer_drag(
        &mut self,
        payload: &LayerDragPayload,
        target: LayerDropTarget,
        alt: bool,
        cx: &mut Context<Self>,
    ) {
        match self.layer_drag_impl(payload, target, alt, cx) {
            Ok(()) => self.set_status_error(None, cx),
            Err(message) => self.show_toast(message, ToastSeverity::Error, cx),
        }
    }

    /// Testable core of [`App::apply_layer_drag`]. Returns the message for a
    /// guard rejection; the caller decides between a toast and the status bar.
    pub(crate) fn layer_drag_impl(
        &mut self,
        payload: &LayerDragPayload,
        target: LayerDropTarget,
        alt: bool,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let text_draft = self.capture_active_text_draft(&payload.source_doc_id, cx);
        self.layer_drag_with_draft(payload, target, alt, text_draft.as_ref(), cx)
    }

    fn layer_drag_with_draft(
        &mut self,
        payload: &LayerDragPayload,
        target: LayerDropTarget,
        alt: bool,
        text_draft: Option<&ActiveTextDraft>,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if payload.core_ids.is_empty() {
            return Err("Layer was deleted. Drop cancelled.".to_string());
        }
        let source_layers =
            self.doc_layers_in_stack_order(&payload.source_doc_id, &payload.core_ids, text_draft)?;

        let same_doc_target = match &target {
            LayerDropTarget::Canvas { doc_id, .. }
            | LayerDropTarget::Tab { doc_id }
            | LayerDropTarget::Panel { doc_id }
                if doc_id == &payload.source_doc_id =>
            {
                Some(doc_id.clone())
            }
            _ => None,
        };
        if let Some(target_doc_id) = same_doc_target {
            if source_layers.len() != 1
                || source_layers
                    .iter()
                    .any(|layer| layer.locked || layer.is_background == Some(true))
            {
                return Ok(());
            }
            let core_id = source_layers[0].id.as_str();
            let count = self.doc_layer_count(&target_doc_id)?;
            let source_index = self
                .sessions
                .get(&target_doc_id)
                .ok_or_else(|| "the document is not open".to_string())?
                .loaded_document()
                .content_snapshot()
                .layers
                .iter()
                .position(|layer| layer.id == core_id)
                .ok_or_else(|| "Layer was deleted. Drop cancelled.".to_string())?;
            if count == 0 || source_index + 1 == count {
                return Ok(());
            }
            return self
                .apply_doc_command(
                    &target_doc_id,
                    Command::Reorder {
                        id: core_id.to_string(),
                        to: count - 1,
                    },
                    cx,
                )
                .map_err(ApplyFailure::into_message);
        }

        if alt {
            if source_layers
                .iter()
                .any(|layer| layer.is_background == Some(true))
            {
                return Err("Cannot move Background layer. Drop cancelled.".to_string());
            }
            if source_layers.iter().any(|layer| layer.locked) {
                return Err("Cannot move a locked layer. Drop cancelled.".to_string());
            }
            if self.doc_layer_count(&payload.source_doc_id)? <= source_layers.len() {
                return Err(
                    "Cannot move the last layer from a document. Drop cancelled.".to_string(),
                );
            }
        }

        let target = match target {
            LayerDropTarget::NewDocument => {
                if self.document_tabs.len() >= MAX_DOCUMENTS {
                    return Err("Workspace full: close a document first".to_string());
                }
                if 1 + source_layers.len() > MAX_LAYERS {
                    return Err(format!(
                        "Adding {} layers would exceed max {MAX_LAYERS} layers",
                        source_layers.len()
                    ));
                }
                let (width, height) = if source_layers.len() == 1 {
                    (
                        source_layers[0].width.max(1.0).round() as u32,
                        source_layers[0].height.max(1.0).round() as u32,
                    )
                } else {
                    let (_, _, group_w, group_h) = layers_union_aabb(&source_layers);
                    (
                        group_w.max(1.0).round() as u32,
                        group_h.max(1.0).round() as u32,
                    )
                };
                let name = if source_layers[0].name.is_empty() {
                    "Image".to_string()
                } else {
                    source_layers[0].name.clone()
                };
                self.create_new_named_document(
                    name,
                    width,
                    height,
                    NewDocBackground::Transparent,
                    cx,
                )?;
                let doc_id = self.active_doc_id()?;
                LayerDropTarget::Tab { doc_id }
            }
            other => other,
        };

        let (target_doc_id, at) = match &target {
            LayerDropTarget::Canvas { doc_id, at } => (doc_id.clone(), Some(*at)),
            LayerDropTarget::Tab { doc_id } | LayerDropTarget::Panel { doc_id } => {
                (doc_id.clone(), None)
            }
            LayerDropTarget::NewDocument => unreachable!("resolved above"),
        };

        if self.doc_layer_count(&target_doc_id)? + source_layers.len() > MAX_LAYERS {
            return Err(if source_layers.len() == 1 {
                format!("Target document reached max {MAX_LAYERS} layers")
            } else {
                format!(
                    "Adding {} layers would exceed max {MAX_LAYERS} layers",
                    source_layers.len()
                )
            });
        }
        let (doc_w, doc_h) = self.doc_size(&target_doc_id)?;
        let transforms = cross_doc_transforms(&source_layers, doc_w, doc_h, at);

        let mut raster_pixels: Vec<Option<super::selection::ClipboardImage>> =
            Vec::with_capacity(source_layers.len());
        for source_layer in &source_layers {
            if matches!(source_layer.layer_type, LayerType::Raster) {
                let image = self
                    .sessions
                    .get(&payload.source_doc_id)
                    .and_then(|session| {
                        session
                            .loaded_document()
                            .document
                            .get_layer(&source_layer.id)
                    })
                    .map(|layer| super::selection::ClipboardImage {
                        width: layer.width,
                        height: layer.height,
                        pixels: layer.to_row_major(),
                    })
                    .ok_or_else(|| "the source layer has no pixel store".to_string())?;
                raster_pixels.push(Some(image));
            } else {
                raster_pixels.push(None);
            }
        }

        let new_ids = self.next_unused_layer_ids(&target_doc_id, source_layers.len())?;
        let mut seeded: Vec<String> = Vec::new();
        let mut applied_count = 0usize;
        for (offset, (((source_layer, pixels), transform), new_id)) in source_layers
            .iter()
            .zip(raster_pixels)
            .zip(transforms)
            .zip(new_ids.iter())
            .enumerate()
        {
            if let Some(image) = pixels {
                if let Err(error) = self.seed_layer(
                    &target_doc_id,
                    new_id,
                    image.width,
                    image.height,
                    image.pixels,
                ) {
                    if let Some(session) = self.sessions.get_mut(&target_doc_id) {
                        let doc = &mut session.loaded_document_mut().document;
                        for _ in 0..applied_count {
                            let _ = doc.apply_command((Command::Undo, None));
                        }
                    }
                    self.remove_seeded_layers(&target_doc_id, &seeded);
                    return Err(error);
                }
                if let Some(layer) = self
                    .sessions
                    .get(&target_doc_id)
                    .and_then(|session| session.loaded_document().document.get_layer(new_id))
                {
                    layer.grid().prewarm_mips();
                }
                seeded.push(new_id.clone());
            }

            if let Some(error) = super::layers::injected_structural_failure() {
                if let Some(session) = self.sessions.get_mut(&target_doc_id) {
                    let doc = &mut session.loaded_document_mut().document;
                    for _ in 0..applied_count {
                        let _ = doc.apply_command((Command::Undo, None));
                    }
                }
                self.remove_seeded_layers(&target_doc_id, &seeded);
                return Err(error);
            }

            let is_background = source_layer.is_background == Some(true);
            let (locked, lock_transparency, lock_position, lock_rotation) = if is_background {
                (false, source_layer.lock_transparency, None, None)
            } else {
                (
                    source_layer.locked,
                    source_layer.lock_transparency,
                    source_layer.lock_position,
                    source_layer.lock_rotation,
                )
            };
            let source_mask_state = self
                .sessions
                .get(&payload.source_doc_id)
                .and_then(|session| {
                    session
                        .loaded_document()
                        .document
                        .get_mask(&source_layer.id)
                })
                .map(|mask| mask.current_state());
            if let Some(mask_state) = source_mask_state
                && let Some(session) = self.sessions.get_mut(&target_doc_id)
            {
                session
                    .loaded_document_mut()
                    .document
                    .add_mask_state(new_id, mask_state);
            }
            let dx = transform.x - source_layer.transform.x;
            let dy = transform.y - source_layer.transform.y;
            let mask = source_layer.mask.clone().map(|mut mask| {
                mask.transform.x += dx;
                mask.transform.y += dy;
                mask
            });
            let command = Command::AddLayerWithState {
                id: new_id.clone(),
                name: source_layer.name.clone(),
                width: source_layer.width,
                height: source_layer.height,
                index: offset,
                transform,
                opacity: source_layer.opacity,
                blend_mode: source_layer.blend_mode.clone(),
                visible: source_layer.visible,
                locked,
                layer_type: Some(source_layer.layer_type.clone()),
                shape_params: source_layer.shape_params.clone(),
                text_data: source_layer.text_data.clone(),
                basic_adjustment: source_layer.basic_adjustment.clone(),
                lock_transparency,
                lock_position,
                lock_rotation,
                mask,
                clipping_mask: source_layer.clipping_mask,
            };
            let applied = self
                .sessions
                .get_mut(&target_doc_id)
                .ok_or_else(|| "the document is not open".to_string())?
                .loaded_document_mut()
                .document
                .apply_command((command, None));
            if let Err(error) = applied {
                if let Some(session) = self.sessions.get_mut(&target_doc_id) {
                    let doc = &mut session.loaded_document_mut().document;
                    for _ in 0..applied_count {
                        let _ = doc.apply_command((Command::Undo, None));
                    }
                }
                self.remove_seeded_layers(&target_doc_id, &seeded);
                return Err(error.to_string());
            }
            applied_count += 1;
        }
        if applied_count >= 2
            && let Some(session) = self.sessions.get_mut(&target_doc_id)
        {
            let label = format!("Copy {applied_count} layers");
            session
                .loaded_document_mut()
                .document
                .coalesce_native_entries(applied_count, &label);
        }
        self.sessions
            .mark_history_dirty(&target_doc_id)
            .map_err(|error| format!("dirty state failed: {error:?}"))?;
        let target_active = self
            .active_document
            .as_ref()
            .is_some_and(|document| document.doc_id == target_doc_id);
        if target_active {
            self.project_layers_with_selections(&new_ids, cx);
            self.refresh_after_edit(cx)?;
            self.project_history(cx);
        } else {
            self.project_tabs(cx);
        }
        cx.notify();

        if alt {
            let moved_ids: Vec<String> =
                source_layers.iter().map(|layer| layer.id.clone()).collect();
            self.apply_doc_command(
                &payload.source_doc_id,
                Command::DeleteLayers { ids: moved_ids },
                cx,
            )
            .map_err(ApplyFailure::into_message)?;
        }
        Ok(())
    }

    /// Layers-panel row drop: a same-document drag reorders to that exact row
    /// position (`Above`/`Below` of the target's midline), a cross-document drag
    /// copies/moves into the active document's top of stack.
    pub(crate) fn drop_layer_on_row(
        &mut self,
        payload: &LayerDragPayload,
        to_row: u64,
        position: InsertPosition,
        alt: bool,
        cx: &mut Context<Self>,
    ) {
        let active = self.state.read(cx).document_id.clone();
        let same_document =
            active.is_none() || active.as_deref() == Some(payload.source_doc_id.as_str());
        if same_document {
            if payload.core_ids.len() > 1 {
                return;
            }
            let (from_row, blocked) = {
                let state = self.state.read(cx);
                let from_index = payload
                    .primary_core_id()
                    .and_then(|core_id| {
                        state
                            .layers
                            .iter()
                            .position(|row| row.core_id.as_deref() == Some(core_id))
                    })
                    .or_else(|| state.layers.iter().position(|row| row.id == payload.row_id));
                let blocked = from_index.is_some_and(|index| {
                    state
                        .layer_flags
                        .get(index)
                        .is_some_and(|flags| flags.locked || flags.is_background)
                });
                let from_row = from_index
                    .and_then(|index| state.layers.get(index).map(|row| row.id))
                    .or(Some(payload.row_id));
                (from_row, blocked)
            };
            if blocked {
                return;
            }
            if let Some(from_row) = from_row {
                self.reorder_layer_with_position(from_row, to_row, position, cx);
            }
        } else if let Some(active) = active
            && !payload.core_ids.is_empty()
        {
            self.apply_layer_drag(payload, LayerDropTarget::Panel { doc_id: active }, alt, cx);
        }
    }

    /// Add decoded files as raster layers to `doc_id`. Every file must decode
    /// before the first layer is created, so a corrupt file leaves the document
    /// untouched.
    pub(crate) fn drop_files_as_layers(
        &mut self,
        paths: &[PathBuf],
        doc_id: &str,
        base: (f64, f64),
        center: bool,
        cx: &mut Context<Self>,
    ) -> Result<usize, String> {
        if paths.is_empty() {
            return Ok(0);
        }
        if self.doc_layer_count(doc_id)? + paths.len() > MAX_LAYERS {
            return Err(format!(
                "Adding {} files would exceed max {} layers",
                paths.len(),
                MAX_LAYERS
            ));
        }
        let file_io = self.ensure_file_io()?;
        let mut decoded = Vec::with_capacity(paths.len());
        for path in paths {
            let name = path
                .file_name()
                .and_then(std::ffi::OsStr::to_str)
                .filter(|name| !name.is_empty())
                .unwrap_or("Imported")
                .to_string();
            let image = crate::services::image_files::decode_import(file_io.as_ref(), path)
                .map_err(|error| format!("Failed to load {name}: {}", error.code()))?;
            decoded.push((name, image));
        }
        let mut added = 0;
        for (index, (name, image)) in decoded.into_iter().enumerate() {
            let mut x = base.0 + index as f64 * CASCADE_OFFSET_PX;
            let mut y = base.1 + index as f64 * CASCADE_OFFSET_PX;
            if center {
                x -= image.width as f64 / 2.0;
                y -= image.height as f64 / 2.0;
            }
            let id = self.next_unused_layer_id(doc_id)?;
            self.seed_layer(doc_id, &id, image.width, image.height, image.rgba)?;
            if let Some(pixels) = self
                .sessions
                .get(doc_id)
                .and_then(|session| session.loaded_document().document.get_layer(&id))
            {
                pixels.grid().prewarm_mips();
            }
            let insert_index = self.insert_index_above_active(doc_id, cx);
            if let Err(error) = self.apply_doc_command(
                doc_id,
                Command::AddLayer {
                    id: id.clone(),
                    name,
                    width: image.width as f64,
                    height: image.height as f64,
                    index: insert_index,
                    x: Some(x),
                    y: Some(y),
                    layer_type: Some(LayerType::Raster),
                    shape_params: None,
                    text_data: None,
                },
                cx,
            ) {
                if !error.command_applied()
                    && let Some(session) = self.sessions.get_mut(doc_id)
                {
                    session.loaded_document_mut().document.remove_layer(&id);
                }
                return Err(error.into_message());
            }
            added += 1;
        }
        if added >= 2 {
            let label = format!("Import {added} images");
            if let Some(session) = self.sessions.get_mut(doc_id) {
                session
                    .loaded_document_mut()
                    .document
                    .coalesce_native_entries(added, &label);
            }
            if self
                .active_document
                .as_ref()
                .is_some_and(|document| document.doc_id == doc_id)
            {
                self.project_history(cx);
            }
        }
        Ok(added)
    }

    /// Apply one command to `doc_id`, refreshing the panels and display only
    /// when that document is active. Unlike [`App::apply_core_command`] this is
    /// safe for a tab that is not the active document.
    pub(crate) fn apply_doc_command(
        &mut self,
        doc_id: &str,
        command: Command,
        cx: &mut Context<Self>,
    ) -> Result<(), ApplyFailure> {
        if let Some(error) = super::layers::injected_structural_failure() {
            return Err(ApplyFailure::rejected(error));
        }
        let added_layer = match &command {
            Command::AddLayer { id, .. } | Command::AddLayerWithState { id, .. } => {
                Some(id.clone())
            }
            _ => None,
        };
        self.sessions
            .get_mut(doc_id)
            .ok_or_else(|| ApplyFailure::rejected("the document is not open"))?
            .loaded_document_mut()
            .document
            .apply_command((command, None))
            .map_err(|error| ApplyFailure::rejected(error.to_string()))?;
        self.sessions
            .mark_history_dirty(doc_id)
            .map_err(|error| ApplyFailure::after_apply(format!("dirty state failed: {error:?}")))?;
        let active = self
            .active_document
            .as_ref()
            .is_some_and(|document| document.doc_id == doc_id);
        if active {
            self.project_layers_with_selection(added_layer.as_deref(), cx);
            self.refresh_after_edit(cx)
                .map_err(ApplyFailure::after_apply)?;
        } else {
            self.project_tabs(cx);
        }
        cx.notify();
        Ok(())
    }

    fn doc_layers_in_stack_order(
        &self,
        doc_id: &str,
        core_ids: &[String],
        text_draft: Option<&ActiveTextDraft>,
    ) -> Result<Vec<PtzLayer>, String> {
        let Some(session) = self.sessions.get(doc_id) else {
            return Err("Source document was closed. Drop cancelled.".to_string());
        };
        let snapshot = session.loaded_document().content_snapshot();
        let wanted: std::collections::HashSet<&str> = core_ids.iter().map(String::as_str).collect();
        let resolved: Vec<PtzLayer> = snapshot
            .layers
            .iter()
            .filter(|layer| wanted.contains(layer.id.as_str()))
            .map(|layer| {
                let mut layer = layer.as_ref().clone();
                if matches!(layer.layer_type, LayerType::Text)
                    && let Some(draft) = text_draft.filter(|draft| draft.layer_id == layer.id)
                {
                    let (width, height) = if draft.data.box_mode
                        == photrez_core::document::layer_params::TextBoxMode::Area
                    {
                        (
                            draft.data.box_width.max(1.0),
                            draft.data.box_height.max(1.0),
                        )
                    } else if draft.preview.0 > 0 && draft.preview.1 > 0 {
                        (f64::from(draft.preview.0), f64::from(draft.preview.1))
                    } else {
                        (layer.width, layer.height)
                    };
                    layer.width = width;
                    layer.height = height;
                    layer.text_data = Some(draft.data.clone());
                }
                layer
            })
            .collect();
        if resolved.len() != wanted.len() {
            return Err("Layer was deleted. Drop cancelled.".to_string());
        }
        Ok(resolved)
    }

    fn remove_seeded_layers(&mut self, doc_id: &str, seeded: &[String]) {
        if let Some(session) = self.sessions.get_mut(doc_id) {
            let doc = &mut session.loaded_document_mut().document;
            for id in seeded {
                doc.remove_layer(id);
            }
        }
    }

    pub(crate) fn doc_layer_count(&self, doc_id: &str) -> Result<usize, String> {
        self.sessions
            .get(doc_id)
            .map(|session| session.loaded_document().content_snapshot().layers.len())
            .ok_or_else(|| "the document is not open".to_string())
    }

    fn doc_size(&self, doc_id: &str) -> Result<(f64, f64), String> {
        self.sessions
            .get(doc_id)
            .map(|session| session.loaded_document().content_snapshot())
            .map(|content| (content.width, content.height))
            .ok_or_else(|| "the document is not open".to_string())
    }
}

fn layers_union_aabb(layers: &[PtzLayer]) -> (f64, f64, f64, f64) {
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for layer in layers {
        let (frame_w, frame_h) = super::transform_geometry::layer_frame_size(layer);
        let (x, y, w, h) =
            super::transform_geometry::layer_aabb(&layer.transform, frame_w, frame_h);
        min_x = min_x.min(x);
        min_y = min_y.min(y);
        max_x = max_x.max(x + w);
        max_y = max_y.max(y + h);
    }
    if !min_x.is_finite() || !min_y.is_finite() || !max_x.is_finite() || !max_y.is_finite() {
        return (0.0, 0.0, 1.0, 1.0);
    }
    (
        min_x,
        min_y,
        (max_x - min_x).max(0.0),
        (max_y - min_y).max(0.0),
    )
}

fn cross_doc_transforms(
    layers: &[PtzLayer],
    doc_w: f64,
    doc_h: f64,
    at: Option<(f64, f64)>,
) -> Vec<Transform2D> {
    let (min_x, min_y, group_w, group_h) = layers_union_aabb(layers);
    let (dst_x, dst_y) = match at {
        Some(at) => (at.0 - group_w / 2.0, at.1 - group_h / 2.0),
        None => (
            ((doc_w - group_w) / 2.0).max(0.0),
            ((doc_h - group_h) / 2.0).max(0.0),
        ),
    };
    let dx = dst_x - min_x;
    let dy = dst_y - min_y;
    layers
        .iter()
        .map(|layer| Transform2D {
            x: layer.transform.x + dx,
            y: layer.transform.y + dy,
            ..layer.transform.clone()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{InsertPosition, resolve_row_drop};

    #[test]
    fn row_drop_resolves_the_post_removal_index() {
        assert_eq!(
            resolve_row_drop(3, 1, InsertPosition::Above, false, 5),
            (InsertPosition::Above, 1),
            "moving a lower row above a higher one lands on the target index"
        );
        assert_eq!(
            resolve_row_drop(1, 3, InsertPosition::Below, false, 5),
            (InsertPosition::Below, 3),
            "moving a higher row below a lower one lands after the target"
        );
        assert_eq!(
            resolve_row_drop(1, 4, InsertPosition::Below, true, 5),
            (InsertPosition::Above, 3),
            "a drop under the pinned Background clamps above it"
        );
        assert_eq!(
            resolve_row_drop(2, 3, InsertPosition::Above, false, 5).1,
            2,
            "dropping above the row just below is a no-op"
        );
        assert_eq!(
            resolve_row_drop(2, 1, InsertPosition::Below, false, 5).1,
            2,
            "dropping below the row just above is a no-op"
        );
    }
}
