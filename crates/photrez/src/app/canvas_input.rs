use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::{
    Bounds, Context, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, Window,
};
use photrez_core::document::content::{
    LayerType, PtzDocumentContent, PtzLayer, SelectionShape as CoreSelectionShape, SelectionState,
};
use photrez_core::document::layer_params::{
    ShapeFill, ShapeKind, ShapeParams, ShapeStroke, TextData,
};
use photrez_core::protocol::{Command, TransformPatch};
use photrez_core::raster::paint::raster::RasterTip;
use photrez_core::raster::tile::TilePatch;

use super::App;
use super::transform_move::TransformDragUpdate;
use crate::input_policy::{
    BrushTarget, CursorContext, CursorPolicy, PaintTarget, PendingGesture, brush,
};
use crate::services::document::LoadedDocument;
use crate::state::{SelectionShape, ToolId};

/// A Selection press shorter than this in screen pixels is a click, not a drag.
const SELECTION_CLICK_SLOP_PX: f64 = 2.0;

fn crop_replacement_drag_started(pending: &PendingGesture) -> bool {
    let dx = pending.last_screen.0 - pending.start_screen.0;
    let dy = pending.last_screen.1 - pending.start_screen.1;
    dx * dx + dy * dy >= 9.0
}

fn modern_crop_drag_started(pending: &PendingGesture) -> bool {
    let dx = (pending.last_screen.0 - pending.start_screen.0).abs();
    let dy = (pending.last_screen.1 - pending.start_screen.1).abs();
    dx >= 5.0 || dy >= 5.0
}

fn crop_canvas_click_within_restore_tolerance(pending: &PendingGesture) -> bool {
    (pending.last.0 - pending.start.0).abs() <= 2.0
        && (pending.last.1 - pending.start.1).abs() <= 2.0
}

#[derive(Clone, PartialEq, Debug, gpui_kit::Action)]
#[action(namespace = photrez, no_json)]
pub(crate) struct SetCanvasTool(pub ToolId);

#[derive(Clone, PartialEq, Debug, Default, gpui_kit::Action)]
#[action(namespace = photrez, no_json)]
pub(crate) struct CancelCanvasGesture;

/// Alt+Right brush adjustment: the size/hardness and screen origin captured when
/// the drag starts; live deltas follow the 0.5%/px size and 0.004/px hardness curves.
#[derive(Clone, Copy, Debug)]
pub(crate) struct BrushAdjust {
    pub eraser: bool,
    pub start_size: f64,
    pub start_hardness: f64,
    pub start_screen: (f32, f32),
}

#[derive(Clone, PartialEq, Debug, Default, gpui_kit::Action)]
#[action(namespace = photrez, no_json)]
pub(crate) struct ToggleChromeAction;

#[derive(Clone, PartialEq, Debug, Default, gpui_kit::Action)]
#[action(namespace = photrez, no_json)]
pub(crate) struct ToggleSelectionShape;

#[derive(Clone, PartialEq, Debug, Default, gpui_kit::Action)]
#[action(namespace = photrez, no_json)]
pub(crate) struct DecreaseBrushSize;

#[derive(Clone, PartialEq, Debug, Default, gpui_kit::Action)]
#[action(namespace = photrez, no_json)]
pub(crate) struct IncreaseBrushSize;

#[derive(Clone, PartialEq, Debug, Default, gpui_kit::Action)]
#[action(namespace = photrez, no_json)]
pub(crate) struct DecreaseBrushHardness;

#[derive(Clone, PartialEq, Debug, Default, gpui_kit::Action)]
#[action(namespace = photrez, no_json)]
pub(crate) struct IncreaseBrushHardness;

mod actions;
mod brush_stroke;
mod pointer;
mod selection_rotation;
mod test_accessors;
mod tool_applies;
pub(crate) use brush_stroke::BrushAnchor;
pub(crate) use selection_rotation::selection_handle_at;
pub(crate) use tool_applies::{FillBackgroundAction, FillForegroundAction, tight_changed_region};

impl App {
    /// Drop the platform pointer capture and the shared slot (lost window).
    pub(crate) fn release_canvas_pointer(&self, window: &mut gpui_kit::Window) {
        let Some(captured) = self.canvas_capture.get() else {
            return;
        };
        match window.captured_hitbox() {
            // A slider, picker or navigator owns the pointer: leave it alone.
            Some(current) if current != captured => return,
            Some(_) => window.release_pointer(),
            None => {}
        }
        self.canvas_capture.set(None);
    }

    /// Tear down every pointer capture, drag state, and native cursor override on window deactivation.
    pub(crate) fn handle_window_deactivated(
        &mut self,
        window: &mut gpui_kit::Window,
        cx: &mut Context<Self>,
    ) {
        self.canvas_capture.set(None);
        self.color_picker_capture.set(None);
        {
            let bounds = &self.state.read(cx).bounds;
            bounds.slider_capture.set(None);
            bounds.print_preview_capture.set(None);
            bounds.brush_menu_capture.set(None);
            bounds.nav_zoom_capture.set(None);
            bounds.nav_pan_capture.set(None);
        }
        crate::views::dialogs::print::clear_preview_drag();
        window.release_pointer();
        self.clear_layer_drag_and_hover(cx);
        self.cancel_canvas_gesture(cx);
        self.release_navigation(Some(window), cx);
        crate::app::ring_overlay::hide();
    }

    /// Whether a modal dialog or a background document command owns the input.
    pub(crate) fn modal_input_active(&self, cx: &Context<Self>) -> bool {
        self.state.read(cx).active_dialog.is_some()
            || self.state.read(cx).loading.is_some()
            || self.document_job.is_some()
    }

    /// Window-global shortcuts stand down during text, numeric or dialog input.
    pub(crate) fn shortcut_input_blocked(&self, cx: &Context<Self>) -> bool {
        let state = self.state.read(cx);
        state.text_edit.is_some()
            || state.num_field.is_some()
            || state.crop.edit.is_some()
            || state.color_picker.is_some()
            || state.rename_layer.is_some()
            || state.active_dialog.is_some()
            || state.loading.is_some()
            || state
                .open_select
                .is_some_and(crate::app::font_picker::is_font_picker)
    }

    pub(crate) fn cancel_crop_gesture(&mut self, cx: &mut Context<Self>) -> bool {
        let crop_drag = self.crop_drag.take();
        let pending_crop = self
            .pending_gesture
            .as_ref()
            .is_some_and(|gesture| gesture.tool == ToolId::Crop);
        let pending_crop_start = pending_crop
            .then(|| {
                self.pending_gesture
                    .take()
                    .and_then(|gesture| gesture.crop_start)
            })
            .flatten();
        if crop_drag.is_none() && !pending_crop {
            if self.state.read(cx).active_tool == ToolId::Crop {
                self.snap_guides.clear();
                self.cancel_crop(cx);
                return true;
            }
            return false;
        }
        self.snap_guides.clear();
        self.stop_edge_scroll();
        self.input.cancel();
        self.stroke_preview = None;
        self.state.update(cx, |state, _| {
            state.hud = None;
            state.gradient_badge = None;
            state.crop.hidden_preview = None;
            if let Some(drag) = crop_drag {
                crate::app::crop::restore_crop_snapshot(state, drag.start_snapshot);
            } else if let Some(snapshot) = pending_crop_start {
                crate::app::crop::restore_crop_snapshot(state, snapshot);
            } else {
                state.crop.rect = None;
                state.crop.offset = (0.0, 0.0);
                state.crop.rotation = 0.0;
            }
        });
        cx.notify();
        true
    }

    /// Drop any in-flight canvas gesture before the active tool changes.
    pub(crate) fn cancel_canvas_gesture(&mut self, cx: &mut Context<Self>) {
        self.stop_edge_scroll();
        self.clear_brush_axis();
        self.clear_shape_preview();
        self.alt_sampling = false;
        self.picker_canvas_sampling = false;
        self.brush_adjust = None;
        self.cancel_move_marquee(cx);
        self.cancel_canvas_cross_doc_drag(cx);
        self.state.update(cx, |state, _| state.hud = None);
        self.cancel_transform_drag(cx);
        self.cancel_selection_rotation(cx);
        self.cancel_selection_move(cx);
        self.cancel_slider_preview(cx);
        let had_crop_drag = self.crop_drag.take().is_some();
        let had_brush = self.input.has_active_brush();
        let had_preview = self.state.read(cx).selection_drag.is_some();
        let tool = self.state.read(cx).active_tool;
        if had_brush || had_preview || had_crop_drag || self.pending_gesture.is_some() {
            self.input.cancel();
            self.stroke_preview = None;
            self.pending_gesture = None;
            if tool == ToolId::Crop {
                self.snap_guides.clear();
            }
            self.state.update(cx, |state, _| {
                state.selection_drag = None;
                state.gradient_badge = None;
                if tool == ToolId::Crop {
                    state.crop.rect = None;
                    state.crop.hidden_preview = None;
                    state.crop.history.clear();
                    state.crop.redo.clear();
                    state.crop.offset = (0.0, 0.0);
                    state.crop.rotation = 0.0;
                }
            });
            if had_brush {
                let _ = self.refresh_active_canvas(cx);
            }
            cx.notify();
        }
    }

    fn finish_pointer_gesture(&mut self, pending: PendingGesture, cx: &mut Context<Self>) {
        self.clear_shape_preview();
        if pending.crop_modern_create {
            self.snap_guides.clear();
        }
        self.state.update(cx, |state, _| {
            state.selection_drag = None;
            state.gradient_badge = None;
        });
        let result = match pending.tool {
            ToolId::Selection => {
                let (start_x, start_y) = pending.start_screen;
                let (end_x, end_y) = pending.last_screen;
                if (end_x - start_x).abs() <= SELECTION_CLICK_SLOP_PX
                    && (end_y - start_y).abs() <= SELECTION_CLICK_SLOP_PX
                {
                    self.deselect(cx)
                } else {
                    let rect = gesture_rect(&pending);
                    let rect = if let Ok((doc_w, doc_h)) = self.active_document_size() {
                        clamp_selection_rect(rect, doc_w, doc_h)
                    } else {
                        rect
                    };
                    self.apply_selection(rect, cx)
                }
            }
            ToolId::Crop => {
                let classic = self.state.read(cx).crop.interaction
                    == crate::crop_geometry::CropInteraction::Classic;
                let canvas_click = crop_canvas_click_within_restore_tolerance(&pending);
                if pending.crop_modern_create {
                    if pending.crop_modern_drag_started {
                        let (start, end) = pending
                            .crop_modern_preview
                            .map_or((pending.start, pending.last), |[x, y, width, height]| {
                                ((x, y), (x + width, y + height))
                            });
                        self.create_modern_crop_from_drag(start, end, pending.shift, cx)
                    } else if pending.crop_start.is_none() {
                        self.create_default_modern_crop(cx)
                    } else {
                        Ok(())
                    }
                } else if pending.crop_pasteboard {
                    if pending.crop_replacement_started || crop_replacement_drag_started(&pending) {
                        Ok(())
                    } else {
                        self.state.update(cx, |state, _| {
                            if let Some(snapshot) = pending.crop_start {
                                state.crop.hidden_preview = Some(snapshot);
                                state.crop.rect = None;
                                state.crop.rotation = 0.0;
                            }
                        });
                        cx.notify();
                        Ok(())
                    }
                } else if classic
                    && pending.crop_start.is_none()
                    && canvas_click
                    && let Ok((doc_w, doc_h)) = self.active_document_size()
                {
                    if let (Some((viewport_w, viewport_h)), Some(mut camera)) =
                        (self.viewport_size(), self.effective_camera())
                    {
                        camera.center_on(
                            (doc_w / 2.0) as f32,
                            (doc_h / 2.0) as f32,
                            viewport_w,
                            viewport_h,
                        );
                        self.set_camera(camera, cx);
                    }
                    self.state.update(cx, |state, _| {
                        if let Some(snapshot) = state.crop.hidden_preview.take() {
                            crate::app::crop::restore_crop_snapshot(state, snapshot);
                        } else {
                            state.crop.rect = Some([0.0, 0.0, doc_w, doc_h]);
                            state.crop.offset = (0.0, 0.0);
                            state.crop.rotation = 0.0;
                        }
                    });
                    cx.notify();
                    Ok(())
                } else {
                    let ratio = crate::app::crop::crop_resize_ratio(self.state.read(cx));
                    let frame =
                        crate::crop_geometry::drag_create(pending.start, pending.last, ratio);
                    self.state.update(cx, |state, _| {
                        state.crop.rect = Some(frame);
                        state.crop.hidden_preview = None;
                        state.crop.offset = (0.0, 0.0);
                        state.crop.rotation = 0.0;
                    });
                    cx.notify();
                    Ok(())
                }
            }
            ToolId::Shape => self.apply_shape_gesture(&pending, cx),
            ToolId::Gradient => self.apply_gradient(pending.start, pending.last, pending.shift, cx),
            ToolId::Move => self.apply_move(pending.start, pending.last, cx),
            ToolId::Text => {
                // A drag past the click threshold creates an Area box; a click stays point text.
                let dx = pending.last_screen.0 - pending.start_screen.0;
                let dy = pending.last_screen.1 - pending.start_screen.1;
                let box_rect = ((dx * dx + dy * dy).sqrt() > 3.0)
                    .then(|| normalized_rect(pending.start, pending.last));
                self.apply_text(pending.start, box_rect, cx)
            }
            _ => Ok(()),
        };
        if let Err(error) = result {
            self.show_action_error(error, cx);
        } else {
            self.set_status_error(None, cx);
        }
    }

    pub(crate) fn move_layer(&mut self, core_id: &str, up: bool, cx: &mut Context<Self>) {
        let (from_row, to_row) = {
            let state = self.state.read(cx);
            let Some(index) = state
                .layers
                .iter()
                .position(|row| row.core_id.as_deref() == Some(core_id))
            else {
                return;
            };
            let target = if up {
                index.checked_sub(1)
            } else if index + 1 < state.layers.len() {
                Some(index + 1)
            } else {
                None
            };
            let Some(target) = target else {
                return;
            };
            (state.layers[index].id, state.layers[target].id)
        };
        self.reorder_layer_rows(from_row, to_row, cx);
    }

    /// Reorder one projected layer row through core history so the move survives
    /// reprojection and undo; an unprojected demo row reorders through the app's own
    /// UI state instead and records no history entry.
    pub(crate) fn reorder_layer_rows(
        &mut self,
        from_row: u64,
        to_row: u64,
        cx: &mut Context<Self>,
    ) {
        let projected = {
            let state = self.state.read(cx);
            let from = state.layers.iter().find(|row| row.id == from_row);
            let to = state.layers.iter().find(|row| row.id == to_row);
            match (from, to) {
                (Some(from), Some(to)) => from.core_id.clone().map(|core_id| {
                    (
                        core_id,
                        state
                            .layers
                            .iter()
                            .position(|row| row.id == to.id)
                            .unwrap_or(0),
                    )
                }),
                _ => None,
            }
        };
        let Some((core_id, to_index)) = projected else {
            self.state.update(cx, |state, _| {
                if state.move_layer(from_row, to_row) {
                    state.selected_layer = from_row;
                }
            });
            cx.notify();
            return;
        };
        self.apply_layer_reorder(core_id, to_index, cx);
        cx.notify();
    }

    /// Reorder one row relative to another, landing it above or below the target row
    /// without using the target row's identity; the panel drop handler calls this after
    /// resolving the pointer against the row's bounds and the Background clamp.
    pub(crate) fn reorder_layer_with_position(
        &mut self,
        from_row: u64,
        to_row: u64,
        position: crate::app::cross_doc::InsertPosition,
        cx: &mut Context<Self>,
    ) {
        let (source_index, target_index, source_blocked, is_background_after_target, length) = {
            let state = self.state.read(cx);
            let source_index = state.layers.iter().position(|row| row.id == from_row);
            let target_index = state.layers.iter().position(|row| row.id == to_row);
            let source_blocked = source_index.is_some_and(|i| {
                state
                    .layer_flags
                    .get(i)
                    .is_some_and(|f| f.locked || f.is_background)
            });
            let is_background_after_target =
                target_index.map(|i| state.layer_flags.get(i).is_some_and(|f| f.is_background));
            (
                source_index,
                target_index,
                source_blocked,
                is_background_after_target,
                state.layers.len(),
            )
        };
        if source_blocked {
            cx.notify();
            return;
        }
        let (Some(source_index), Some(target_index)) = (source_index, target_index) else {
            cx.notify();
            return;
        };
        let (_, to_index) = crate::app::cross_doc::resolve_row_drop(
            source_index,
            target_index,
            position,
            is_background_after_target == Some(true) && target_index + 1 == length,
            length,
        );
        if to_index == source_index {
            cx.notify();
            return;
        }
        self.reorder_layer_to_index(from_row, to_index, cx);
    }

    /// Same-document reorder landing at an absolute index: the index is post-removal,
    /// because the core removes the layer, then inserts it at `to_index` (clamped to
    /// the new length).
    fn reorder_layer_to_index(&mut self, from_row: u64, to_index: usize, cx: &mut Context<Self>) {
        let projected = {
            let state = self.state.read(cx);
            state
                .layers
                .iter()
                .find(|row| row.id == from_row)
                .and_then(|row| row.core_id.clone())
        };
        let Some(core_id) = projected else {
            // An unprojected demo row drives no core Reorder; reorder the UI
            // rows directly with the same above/below index math.
            self.state.update(cx, |state, _| {
                if let Some(index) = state.layers.iter().position(|row| row.id == from_row) {
                    let row = state.layers.remove(index);
                    let index = to_index.min(state.layers.len());
                    state.layers.insert(index, row);
                }
                state.selected_layer = from_row;
            });
            cx.notify();
            return;
        };
        self.apply_layer_reorder(core_id, to_index, cx);
        cx.notify();
    }

    fn apply_layer_reorder(&mut self, core_id: String, to_index: usize, cx: &mut Context<Self>) {
        let selected_core = core_id.clone();
        let result = self.active_doc_id().and_then(|doc_id| {
            self.apply_core_command(
                &doc_id,
                Command::Reorder {
                    id: core_id,
                    to: to_index,
                },
                true,
                cx,
            )
        });
        match result {
            Ok(()) => {
                self.project_layers_with_selection(Some(&selected_core), cx);
                self.set_status_error(None, cx);
            }
            Err(error) => self.show_action_error(format!("Reorder: {error}"), cx),
        }
    }

    pub(crate) fn active_doc_id(&self) -> Result<String, String> {
        self.active_document
            .as_ref()
            .map(|document| document.doc_id.clone())
            .ok_or_else(|| "no active document".to_string())
    }

    pub(crate) fn active_loaded(&self) -> Result<(String, &LoadedDocument), String> {
        let doc_id = self.active_doc_id()?;
        let loaded = self
            .sessions
            .get(&doc_id)
            .ok_or_else(|| "active session is missing".to_string())?
            .loaded_document();
        Ok((doc_id, loaded))
    }

    pub(crate) fn active_content(&self) -> Result<(String, PtzDocumentContent), String> {
        let (doc_id, loaded) = self.active_loaded()?;
        let content = loaded.content_snapshot().to_ptz_content();
        Ok((doc_id, content))
    }

    pub(crate) fn active_document_size(&self) -> Result<(f64, f64), String> {
        let (_, loaded) = self.active_loaded()?;
        let content = loaded.content_snapshot();
        Ok((content.width, content.height))
    }

    /// One live rotation of the committed pixel selection about its centre: the
    /// rectangle stays fixed and only the angle moves until release commits one
    /// `SetSelection`.
    pub(crate) fn committed_selection(&self) -> Option<SelectionState> {
        let doc_id = self
            .active_document
            .as_ref()
            .map(|doc| doc.doc_id.clone())?;
        self.sessions
            .get(&doc_id)
            .map(|session| session.loaded_document().content_snapshot())
            .and_then(|content| content.selection.cloned())
    }

    /// The document layer selected in the Layers panel, or the first raster layer when
    /// the rows are not projected (demo/seed state); a projected selection names one
    /// concrete core layer.
    pub(crate) fn selected_layer(&self, cx: &Context<Self>) -> Result<(String, PtzLayer), String> {
        let (doc_id, loaded) = self.active_loaded()?;
        let content = loaded.content_snapshot();
        let state = self.state.read(cx);
        if state.selected_layers.is_empty() && state.layers.iter().any(|row| row.core_id.is_some())
        {
            return Err("no layer is selected".to_string());
        }
        let selected_core = state
            .layers
            .iter()
            .find(|row| row.id == state.selected_layer)
            .and_then(|row| row.core_id.clone());
        let layer = match selected_core {
            Some(core_id) => content
                .layers
                .iter()
                .find(|layer| layer.id == core_id)
                .ok_or_else(|| "the selected layer is missing from the document".to_string())?,
            None => content
                .layers
                .iter()
                .find(|layer| matches!(layer.layer_type, LayerType::Raster))
                .ok_or_else(|| "no raster layer is active".to_string())?,
        };
        Ok((doc_id, layer.as_ref().clone()))
    }

    /// The cursor the canvas should show, from the reachable native inputs.
    pub(crate) fn canvas_cursor_policy(&self, cx: &Context<Self>) -> CursorPolicy {
        // Space starts a pan and wins over every handle cursor, the same
        // priority the 0.1 build's cursor resolver uses.
        if self.pan.is_some() {
            return CursorPolicy::Grabbing;
        }
        if self.space_pressed {
            return CursorPolicy::OpenHand;
        }
        if self.state.read(cx).color_picker.is_some() {
            return CursorPolicy::Crosshair;
        }
        if self.canvas_cross_doc_drag.is_some() {
            return CursorPolicy::Cloning;
        }
        let transform_mode = self
            .transform_drag
            .as_ref()
            .map(|drag| drag.mode)
            .or_else(|| self.group_transform_drag.as_ref().map(|drag| drag.mode));
        if let Some(mode) = transform_mode {
            let rotation = match (
                self.transform_drag.as_ref(),
                self.group_transform_drag.as_ref(),
            ) {
                (Some(drag), _) => drag.start.rotation,
                // Group hit testing and resizing use the unrotated group frame.
                (None, Some(_)) => 0.0,
                (None, None) => 0.0,
            };
            return match mode {
                crate::app::transform_move::TransformMode::Move => {
                    if self.pointer_alt {
                        CursorPolicy::Cloning
                    } else {
                        CursorPolicy::Grabbing
                    }
                }
                crate::app::transform_move::TransformMode::Rotate => CursorPolicy::Rotate,
                crate::app::transform_move::TransformMode::Resize(handle) => {
                    cursor_for_rotated_handle(handle, rotation)
                }
            };
        }
        if self.state.read(cx).active_tool == ToolId::Crop {
            if self.crop_drag.as_ref().is_some_and(|drag| drag.rotate) {
                return CursorPolicy::Rotate;
            }
            if let (Some(rect), Some(position)) = (self.state.read(cx).crop.rect, self.hover_pos) {
                let (doc_w, doc_h) = self
                    .active_document
                    .as_ref()
                    .map(|document| document.canvas.dimensions())
                    .unwrap_or((1, 1));
                if let Some((x, y)) = canvas_doc_coords_free(
                    position,
                    &self.canvas_bounds,
                    (doc_w, doc_h),
                    self.active_camera(),
                ) {
                    let zoom = self
                        .effective_camera()
                        .map(|camera| camera.zoom as f64)
                        .unwrap_or(1.0);
                    let state = self.state.read(cx);
                    return match App::crop_pointer_target_at(
                        (x, y),
                        rect,
                        zoom,
                        state.crop.interaction,
                        state.crop.rotation,
                    ) {
                        Some(crate::app::crop::CropPointerTarget::Resize(handle)) => {
                            crop_cursor_for_handle(
                                handle,
                                state.crop.interaction,
                                state.crop.rotation,
                            )
                        }
                        Some(crate::app::crop::CropPointerTarget::Move) | None => {
                            CursorPolicy::SystemDefault
                        }
                        Some(crate::app::crop::CropPointerTarget::Rotate) => CursorPolicy::Rotate,
                    };
                }
            }
        }
        if self.state.read(cx).active_tool == ToolId::Selection
            && self.selection_edit_mode
            && let (Some(position), Some(selection), Some((doc_w, doc_h))) = (
                self.hover_pos,
                self.committed_selection(),
                self.active_document
                    .as_ref()
                    .map(|document| document.canvas.dimensions()),
            )
            && !selection.inverted.unwrap_or(false)
            && let Some((x, y)) = canvas_doc_coords_free(
                position,
                &self.canvas_bounds,
                (doc_w, doc_h),
                self.active_camera(),
            )
        {
            let zoom = self
                .effective_camera()
                .map(|camera| f64::from(camera.zoom))
                .unwrap_or(1.0);
            if let Some(handle) = selection_handle_at(&selection, (x, y), zoom) {
                return cursor_for_rotated_handle(handle, selection.angle);
            }
        }
        let handle_tool = self.state.read(cx).active_tool;
        if matches!(handle_tool, ToolId::Move | ToolId::Shape)
            && self.state.read(cx).show_transform_controls
            && let (Some(position), Some((doc_w, doc_h))) = (
                self.hover_pos,
                self.active_document
                    .as_ref()
                    .map(|document| document.canvas.dimensions()),
            )
            && let Some((x, y)) = canvas_doc_coords_free(
                position,
                &self.canvas_bounds,
                (doc_w, doc_h),
                self.active_camera(),
            )
        {
            let zoom = self
                .effective_camera()
                .map(|camera| camera.zoom as f64)
                .unwrap_or(1.0);
            if handle_tool == ToolId::Move
                && self.state.read(cx).selected_layers.len() > 1
                && let Some(bounds) = self.state.read(cx).multi_bounds
            {
                let group_transform = photrez_core::document::content::Transform2D {
                    x: bounds.0,
                    y: bounds.1,
                    scale_x: 1.0,
                    scale_y: 1.0,
                    rotation: 0.0,
                    flip_h: false,
                    flip_v: false,
                };
                if let Some(handle) = crate::app::transform_geometry::detect_handle(
                    crate::app::transform_geometry::Point { x, y },
                    &group_transform,
                    bounds.2,
                    bounds.3,
                    zoom,
                ) {
                    return cursor_for_rotated_handle(handle, 0.0);
                }
            }
            if let Ok((_, layer)) = self.selected_layer_for_cursor(cx)
                && (handle_tool == ToolId::Move || matches!(layer.layer_type, LayerType::Shape))
                && crate::app::transform_geometry::layer_can_transform(&layer)
            {
                let (frame_w, frame_h) = crate::app::transform_geometry::layer_frame_size(&layer);
                if let Some(handle) = crate::app::transform_geometry::detect_handle(
                    crate::app::transform_geometry::Point { x, y },
                    &layer.transform,
                    frame_w,
                    frame_h,
                    zoom,
                ) {
                    return cursor_for_rotated_handle(handle, layer.transform.rotation);
                }
            }
        }
        let selected = self.selected_layer(cx).ok();
        let layer_locked = selected
            .as_ref()
            .map(|(_, layer)| layer.locked)
            .unwrap_or(false);
        let layer_paintable = selected
            .as_ref()
            .map(|(_, layer)| matches!(layer.layer_type, LayerType::Raster))
            .unwrap_or(true);
        let layer_hidden = selected.as_ref().is_some_and(|(_, layer)| !layer.visible);
        let eraser_transparency_blocked = selected.as_ref().is_some_and(|(_, layer)| {
            layer.is_background != Some(true) && layer.lock_transparency == Some(true)
        });
        let active_tool = self.state.read(cx).active_tool;
        let tool = if self.state.read(cx).color_picker.is_some()
            || (self.pointer_alt
                && self.brush_adjust.is_none()
                && matches!(active_tool, ToolId::Brush | ToolId::Eraser))
        {
            ToolId::Eyedropper
        } else {
            active_tool
        };
        crate::input_policy::cursor_policy_for_context(CursorContext {
            tool,
            phase: self.input.phase(),
            layer_locked,
            layer_paintable,
            layer_hidden,
            eraser_transparency_blocked,
            dragging: self.transform_drag.is_some(),
            cloning: self.pointer_alt,
        })
    }

    /// Prompt to rasterize when painting on a visible, unlocked Text or Shape layer.
    pub(crate) fn maybe_prompt_rasterize_for_paint(&mut self, cx: &mut Context<Self>) -> bool {
        let Ok((_, layer)) = self.selected_layer(cx) else {
            return false;
        };
        if !layer.visible || layer.locked {
            return false;
        }
        let is_text = match layer.layer_type {
            LayerType::Text => true,
            LayerType::Shape => false,
            _ => return false,
        };
        #[cfg(feature = "agent-bridge")]
        self.record_displaced_consent(cx);
        self.state.update(cx, |state, _| {
            state.rasterize_prompt_is_text = is_text;
            state.open_dialog(crate::state::DialogId::RasterizeLayerPrompt);
        });
        cx.notify();
        true
    }

    pub(crate) fn confirm_rasterize_prompt(&mut self, cx: &mut Context<Self>) {
        self.close_active_dialog(cx);
        if let Err(error) = self.rasterize_selected_layer(cx) {
            self.show_action_error(format!("Rasterize: {error}"), cx);
        }
    }

    pub(crate) fn confirm_paint_adjustment_apply(&mut self, cx: &mut Context<Self>) {
        self.close_active_dialog(cx);
        if let Err(error) = self.apply_basic_adjustment(cx) {
            self.show_action_error(format!("Adjust: {error}"), cx);
        }
    }

    pub(crate) fn confirm_paint_adjustment_as_is(&mut self, cx: &mut Context<Self>) {
        let entry = self.state.read(cx).paint_adjustment_prompt.clone();
        if let Some((doc_id, layer_id, (b, c, s))) = entry {
            self.paint_as_is_adjustments
                .insert((doc_id, layer_id, b, c, s));
        }
        self.close_active_dialog(cx);
    }

    /// The selected raster layer a paint operation may write to.
    pub(crate) fn selected_paint_layer(
        &self,
        allow_locked: bool,
        cx: &Context<Self>,
    ) -> Result<(String, PtzLayer), String> {
        let (doc_id, loaded) = self.active_loaded()?;
        let content = loaded.content_snapshot();
        let state = self.state.read(cx);
        let has_projected_rows = state.layers.iter().any(|row| row.core_id.is_some());
        if has_projected_rows && state.selected_layers.is_empty() {
            return Err("no layer is selected".to_string());
        }
        let primary_core = state
            .layers
            .iter()
            .find(|row| row.id == state.selected_layer)
            .and_then(|row| row.core_id.clone());
        let layer = primary_core
            .as_deref()
            .and_then(|id| content.layers.iter().find(|layer| layer.id == id))
            .or_else(|| {
                content
                    .layers
                    .iter()
                    .find(|layer| matches!(layer.layer_type, LayerType::Raster))
            })
            .ok_or_else(|| "no raster layer is available".to_string())?
            .as_ref()
            .clone();
        if !allow_locked && !layer.visible {
            return Err("the selected layer is hidden".to_string());
        }
        if !allow_locked && layer.locked {
            return Err("the selected layer is locked".to_string());
        }
        if !matches!(layer.layer_type, LayerType::Raster) {
            return Err("the selected layer is not a raster layer".to_string());
        }
        Ok((doc_id, layer))
    }

    /// Whether the active document has a layer the Move marquee could select.
    pub(crate) fn has_selectable_layer(&self) -> bool {
        let Some(doc_id) = self
            .active_document
            .as_ref()
            .map(|document| document.doc_id.clone())
        else {
            return false;
        };
        self.sessions
            .get(&doc_id)
            .map(|session| session.loaded_document().content_snapshot())
            .is_some_and(|content| {
                content.layers.iter().any(|layer| {
                    layer.visible && !layer.locked && layer.is_background != Some(true)
                })
            })
    }

    /// The raster layer a brush stroke targets: unlike [`App::active_paint_target`] it
    /// copies no pixels, because the preview reads the canonical crop and the commit
    /// reads the store.
    fn active_brush_target(&self, cx: &Context<Self>) -> Result<BrushTarget, String> {
        let (doc_id, layer) = self.selected_paint_layer(false, cx)?;
        let loaded = self
            .sessions
            .get(&doc_id)
            .ok_or_else(|| "active session is missing".to_string())?
            .loaded_document();
        let canonical = loaded
            .document
            .get_layer(&layer.id)
            .ok_or_else(|| "the selected layer has no pixel store".to_string())?;
        Ok(BrushTarget {
            doc_id,
            transform: layer.transform.clone(),
            layer_id: layer.id,
            width: canonical.width,
            height: canonical.height,
            is_background: layer.is_background.unwrap_or(false),
        })
    }
}

pub(crate) fn crop_cursor_for_handle(
    handle: crate::app::crop::CropHandle,
    interaction: crate::crop_geometry::CropInteraction,
    rotation: f64,
) -> CursorPolicy {
    use crate::app::crop::CropHandle;
    let base = match handle {
        CropHandle::E => 0.0,
        CropHandle::Se => 45.0,
        CropHandle::S => 90.0,
        CropHandle::Sw => 135.0,
        CropHandle::W => 180.0,
        CropHandle::Nw => 225.0,
        CropHandle::N => 270.0,
        CropHandle::Ne => 315.0,
    };
    let rotation = if interaction == crate::crop_geometry::CropInteraction::Classic {
        rotation
    } else {
        0.0
    };
    let index = (((base + rotation).rem_euclid(360.0) / 45.0) + 0.5).floor() as u8 % 8;
    match index % 4 {
        0 => CursorPolicy::ResizeEw,
        1 => CursorPolicy::ResizeNwse,
        2 => CursorPolicy::ResizeNs,
        _ => CursorPolicy::ResizeNesw,
    }
}

fn cursor_for_rotated_handle(
    handle: crate::app::transform_geometry::Handle,
    rotation: f64,
) -> CursorPolicy {
    use crate::app::transform_geometry::Handle;
    let base = match handle {
        Handle::Rotate => return CursorPolicy::Rotate,
        Handle::Move => return CursorPolicy::SystemDefault,
        Handle::E => 0.0,
        Handle::Se => 45.0,
        Handle::S => 90.0,
        Handle::Sw => 135.0,
        Handle::W => 180.0,
        Handle::Nw => 225.0,
        Handle::N => 270.0,
        Handle::Ne => 315.0,
    };
    let index = ((((base + rotation).rem_euclid(360.0) / 45.0) + 0.5).floor() as u8) % 8;
    match index % 4 {
        0 => CursorPolicy::ResizeEw,
        1 => CursorPolicy::ResizeNwse,
        2 => CursorPolicy::ResizeNs,
        _ => CursorPolicy::ResizeNesw,
    }
}

pub(crate) struct PaintSmoother {
    xs: [f64; 10],
    ys: [f64; 10],
    head: usize,
    size: usize,
    window: usize,
}

impl Default for PaintSmoother {
    fn default() -> Self {
        Self {
            xs: [0.0; 10],
            ys: [0.0; 10],
            head: 0,
            size: 0,
            window: 1,
        }
    }
}

impl PaintSmoother {
    pub(crate) fn set_strength(&mut self, value: f64) {
        let window = if value <= 0.0 {
            1
        } else if value <= 30.0 {
            2 + ((value - 1.0) / 29.0).floor() as usize
        } else if value <= 70.0 {
            4 + ((value - 31.0) / 39.0 * 3.0).floor() as usize
        } else {
            7 + ((value - 71.0) / 29.0 * 4.0).floor() as usize
        };
        self.window = window.clamp(1, 10);
    }

    pub(crate) fn reset(&mut self) {
        self.head = 0;
        self.size = 0;
    }

    pub(crate) fn add(&mut self, x: f64, y: f64) -> (f64, f64) {
        self.xs[self.head] = x;
        self.ys[self.head] = y;
        self.head = (self.head + 1) % self.xs.len();
        self.size = (self.size + 1).min(self.xs.len());
        let n = self.size.min(self.window);
        if n <= 1 {
            return (x, y);
        }
        let mut total = 0.0;
        let mut wx = 0.0;
        let mut wy = 0.0;
        for i in 0..n {
            let index = (self.head + self.xs.len() * 2 - n + i) % self.xs.len();
            let weight = 2f64.powi(i as i32);
            total += weight;
            wx += self.xs[index] * weight;
            wy += self.ys[index] * weight;
        }
        (wx / total, wy / total)
    }
}

pub(crate) fn display_scale(
    bounds: &Rc<Cell<Option<Bounds<Pixels>>>>,
    doc_size: (u32, u32),
    camera: Option<crate::display::canvas_bridge::Camera>,
) -> f64 {
    let Some(bounds) = bounds.get() else {
        return 1.0;
    };
    if doc_size.0 == 0 || doc_size.1 == 0 {
        return 1.0;
    }
    let viewport_w: f32 = bounds.size.width.into();
    let viewport_h: f32 = bounds.size.height.into();
    crate::display::canvas_bridge::camera_placement(
        viewport_w,
        viewport_h,
        doc_size.0 as f32,
        doc_size.1 as f32,
        camera,
    )
    .map(|(_, _, page_w, _)| (page_w / doc_size.0 as f32) as f64)
    .filter(|scale| scale.is_finite() && *scale > 0.0)
    .map(|scale| scale.min(1.0))
    .unwrap_or(1.0)
}

/// The page scale without the 1:1 clamp, so screen chrome follows an enlarged page.
pub(crate) fn display_scale_unclamped(
    bounds: &Rc<Cell<Option<Bounds<Pixels>>>>,
    doc_size: (u32, u32),
    camera: Option<crate::display::canvas_bridge::Camera>,
) -> f64 {
    let Some(bounds) = bounds.get() else {
        return 1.0;
    };
    if doc_size.0 == 0 || doc_size.1 == 0 {
        return 1.0;
    }
    let viewport_w: f32 = bounds.size.width.into();
    let viewport_h: f32 = bounds.size.height.into();
    crate::display::canvas_bridge::camera_placement(
        viewport_w,
        viewport_h,
        doc_size.0 as f32,
        doc_size.1 as f32,
        camera,
    )
    .map(|(_, _, page_w, _)| (page_w / doc_size.0 as f32) as f64)
    .filter(|scale| scale.is_finite() && *scale > 0.0)
    .unwrap_or(1.0)
}

pub(crate) fn canvas_doc_coords_free(
    position: Point<Pixels>,
    bounds: &Rc<Cell<Option<Bounds<Pixels>>>>,
    doc_size: (u32, u32),
    camera: Option<crate::display::canvas_bridge::Camera>,
) -> Option<(f64, f64)> {
    let bounds = bounds.get()?;
    let local_x: f32 = f32::from(position.x) - f32::from(bounds.origin.x);
    let local_y: f32 = f32::from(position.y) - f32::from(bounds.origin.y);
    let viewport_w: f32 = bounds.size.width.into();
    let viewport_h: f32 = bounds.size.height.into();
    let (doc_w, doc_h) = (doc_size.0 as f32, doc_size.1 as f32);
    let (page_x, page_y, page_w, page_h) = crate::display::canvas_bridge::camera_placement(
        viewport_w, viewport_h, doc_w, doc_h, camera,
    )?;
    if page_w <= 0.0 || page_h <= 0.0 {
        return None;
    }
    Some((
        ((local_x - page_x) / page_w * doc_w) as f64,
        ((local_y - page_y) / page_h * doc_h) as f64,
    ))
}

pub(crate) fn canvas_doc_coords(
    position: Point<Pixels>,
    bounds: &Rc<Cell<Option<Bounds<Pixels>>>>,
    doc_size: (u32, u32),
    camera: Option<crate::display::canvas_bridge::Camera>,
) -> Option<(f64, f64)> {
    let bounds = bounds.get()?;
    let local_x: f32 = position.x.into();
    let local_y: f32 = position.y.into();
    let local_x = local_x - f32::from(bounds.origin.x);
    let local_y = local_y - f32::from(bounds.origin.y);
    let viewport_w: f32 = bounds.size.width.into();
    let viewport_h: f32 = bounds.size.height.into();
    let (doc_w, doc_h) = (doc_size.0 as f32, doc_size.1 as f32);
    let (page_x, page_y, page_w, page_h) = crate::display::canvas_bridge::camera_placement(
        viewport_w, viewport_h, doc_w, doc_h, camera,
    )?;
    if local_x < page_x
        || local_y < page_y
        || local_x >= page_x + page_w
        || local_y >= page_y + page_h
    {
        return None;
    }
    let x = ((local_x - page_x) / page_w * doc_w).clamp(0.0, (doc_w - 1.0).max(0.0));
    let y = ((local_y - page_y) / page_h * doc_h).clamp(0.0, (doc_h - 1.0).max(0.0));
    Some((x as f64, y as f64))
}

/// Window position to document coordinates without the page containment test, so
/// pointer-following chrome (the paint cursor ring) stays visible over the pasteboard.
pub(crate) fn canvas_doc_position(
    position: Point<Pixels>,
    bounds: &Rc<Cell<Option<Bounds<Pixels>>>>,
    doc_size: (u32, u32),
    camera: Option<crate::display::canvas_bridge::Camera>,
) -> Option<(f64, f64)> {
    let bounds = bounds.get()?;
    let local_x = f32::from(position.x) - f32::from(bounds.origin.x);
    let local_y = f32::from(position.y) - f32::from(bounds.origin.y);
    let viewport_w: f32 = bounds.size.width.into();
    let viewport_h: f32 = bounds.size.height.into();
    let (doc_w, doc_h) = (doc_size.0 as f32, doc_size.1 as f32);
    let (page_x, page_y, page_w, page_h) = crate::display::canvas_bridge::camera_placement(
        viewport_w, viewport_h, doc_w, doc_h, camera,
    )?;
    let x = (local_x - page_x) / page_w * doc_w;
    let y = (local_y - page_y) / page_h * doc_h;
    if !x.is_finite() || !y.is_finite() {
        return None;
    }
    Some((x as f64, y as f64))
}

/// Snap a drag vector to the nearest 45° while keeping its length.
pub(crate) fn snap_angle_45(start: (f64, f64), end: (f64, f64)) -> (f64, f64) {
    let dx = end.0 - start.0;
    let dy = end.1 - start.1;
    let length = dx.hypot(dy);
    if length == 0.0 {
        return end;
    }
    let step = std::f64::consts::FRAC_PI_4;
    let angle = (dy.atan2(dx) / step).round() * step;
    (
        start.0 + length * angle.cos(),
        start.1 + length * angle.sin(),
    )
}

pub(crate) fn normalized_rect(start: (f64, f64), end: (f64, f64)) -> (f64, f64, f64, f64) {
    let x = start.0.min(end.0);
    let y = start.1.min(end.1);
    let width = (start.0 - end.0).abs().max(1.0);
    let height = (start.1 - end.1).abs().max(1.0);
    (x, y, width, height)
}

fn clamp_selection_rect(
    rect: (f64, f64, f64, f64),
    doc_w: f64,
    doc_h: f64,
) -> (f64, f64, f64, f64) {
    let left = rect.0.clamp(0.0, doc_w);
    let top = rect.1.clamp(0.0, doc_h);
    let right = (rect.0 + rect.2).clamp(0.0, doc_w);
    let bottom = (rect.1 + rect.3).clamp(0.0, doc_h);
    let width = (right - left).max(1.0).min(doc_w.max(1.0));
    let height = (bottom - top).max(1.0).min(doc_h.max(1.0));
    let x = left.min((doc_w - width).max(0.0));
    let y = top.min((doc_h - height).max(0.0));
    (x, y, width, height)
}

/// The pending tool's drag rectangle; selections and shapes honour Shift/Alt.
fn gesture_rect(pending: &PendingGesture) -> (f64, f64, f64, f64) {
    if matches!(pending.tool, ToolId::Selection | ToolId::Shape) {
        return drag_rect(pending.start, pending.last, pending.shift, pending.alt);
    }
    normalized_rect(pending.start, pending.last)
}

/// Pure geometry for a shape drag, including Line/Arrow direction flips.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ShapeBox {
    pub doc_x: f64,
    pub doc_y: f64,
    pub width: f64,
    pub height: f64,
    pub flip_h: bool,
    pub flip_v: bool,
}

const MAX_SHAPE_DIM: f64 = 16_384.0;

pub(crate) fn compute_shape_box(
    kind: photrez_core::document::layer_params::ShapeKind,
    start: (f64, f64),
    end: (f64, f64),
    shift: bool,
    alt: bool,
) -> ShapeBox {
    let is_line = kind == photrez_core::document::layer_params::ShapeKind::Line;
    let cur = if shift && is_line {
        snap_angle_45(start, end)
    } else {
        end
    };
    let mut width = (cur.0 - start.0).abs();
    let mut height = (cur.1 - start.1).abs();
    if shift && !is_line {
        let side = width.max(height);
        width = side;
        height = side;
    }
    if !is_line {
        width = width.max(1.0);
        height = height.max(1.0);
    } else if width < 1e-6 && height < 1e-6 {
        width = 1.0;
    }
    width = width.min(MAX_SHAPE_DIM);
    height = height.min(MAX_SHAPE_DIM);
    let (doc_x, doc_y) = if alt {
        width = (width * 2.0).min(MAX_SHAPE_DIM);
        height = (height * 2.0).min(MAX_SHAPE_DIM);
        (start.0 - width / 2.0, start.1 - height / 2.0)
    } else {
        let dx = cur.0 - start.0;
        let dy = cur.1 - start.1;
        (
            if dx >= 0.0 { start.0 } else { start.0 - width },
            if dy >= 0.0 { start.1 } else { start.1 - height },
        )
    };
    ShapeBox {
        doc_x,
        doc_y,
        width,
        height,
        flip_h: is_line && cur.0 < start.0,
        flip_v: is_line && cur.1 < start.1,
    }
}

/// The Shift/Alt-aware drag rectangle: Shift squares it, Alt grows 2x from center.
pub(crate) fn drag_rect(
    start: (f64, f64),
    end: (f64, f64),
    shift: bool,
    alt: bool,
) -> (f64, f64, f64, f64) {
    let (start_x, start_y) = start;
    let (end_x, end_y) = end;
    let dx = end_x - start_x;
    let dy = end_y - start_y;
    let mut width = dx.abs();
    let mut height = dy.abs();
    if shift {
        let side = width.max(height);
        width = side;
        height = side;
    }
    let (x, y) = if alt {
        let extent_x = width;
        let extent_y = height;
        width = extent_x * 2.0;
        height = extent_y * 2.0;
        (start_x - extent_x, start_y - extent_y)
    } else {
        (
            if dx >= 0.0 { start_x } else { start_x - width },
            if dy >= 0.0 { start_y } else { start_y - height },
        )
    };
    (x, y, width.max(1.0), height.max(1.0))
}

fn hex_color(color: [u8; 4]) -> String {
    format!("#{:02x}{:02x}{:02x}", color[0], color[1], color[2])
}

pub(crate) fn next_layer_id() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    #[cfg(test)]
    if let Some(id) = TEST_LAYER_IDS.with(|ids| ids.borrow_mut().pop()) {
        return id;
    }
    format!("native-layer-{}", NEXT.fetch_add(1, Ordering::Relaxed))
}

#[cfg(test)]
thread_local! {
    /// Ids consumed before the process counter so collision regressions do
    /// not depend on the counter's position in a parallel test run.
    #[allow(
        clippy::missing_const_for_thread_local,
        reason = "the initializer already uses a const block"
    )]
    static TEST_LAYER_IDS: std::cell::RefCell<Vec<String>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

#[cfg(test)]
pub(crate) fn with_layer_ids_for_test<T>(ids: &[&str], body: impl FnOnce() -> T) -> T {
    TEST_LAYER_IDS.with(|slot| {
        *slot.borrow_mut() = ids.iter().rev().map(|id| (*id).to_string()).collect();
    });
    let result = body();
    TEST_LAYER_IDS.with(|slot| slot.borrow_mut().clear());
    result
}

/// One in-flight rotation of the committed pixel selection.
#[derive(Clone, Debug)]
pub(crate) struct SelectionRotationDrag {
    selection: SelectionState,
    start_angle: f64,
    reference_angle: f64,
    pub(crate) preview_angle: f64,
}

/// One in-flight resize of the committed pixel selection by a Ctrl+T handle.
#[derive(Clone, Debug)]
pub(crate) struct SelectionResizeDrag {
    selection: SelectionState,
    handle: crate::app::transform_geometry::Handle,
    /// The press position, so an off-centre grab resizes from the pointer delta.
    start_point: (f64, f64),
    pub(crate) preview: SelectionState,
}

/// One in-flight translation of the committed pixel selection.
#[derive(Clone, Debug)]
pub(crate) struct SelectionMoveDrag {
    start_doc: (f64, f64),
    current_doc: (f64, f64),
    selection: SelectionState,
    moved: bool,
}

#[cfg(test)]
mod tests {
    use super::cursor_for_rotated_handle;
    use super::snap_angle_45;
    use crate::app::transform_geometry::Handle;
    use crate::input_policy::CursorPolicy;

    #[test]
    fn a_rotated_selection_turns_its_handle_cursors() {
        assert_eq!(
            cursor_for_rotated_handle(Handle::E, 0.0),
            CursorPolicy::ResizeEw
        );
        assert_eq!(
            cursor_for_rotated_handle(Handle::E, 90.0),
            CursorPolicy::ResizeNs,
            "a quarter turn swaps the east handle onto the vertical edge"
        );
        assert_eq!(
            cursor_for_rotated_handle(Handle::Se, 90.0),
            CursorPolicy::ResizeNesw
        );
        assert_eq!(
            cursor_for_rotated_handle(Handle::Rotate, 33.0),
            CursorPolicy::Rotate,
            "the pin keeps the rotate cursor at every angle"
        );
    }

    #[test]
    fn snap_angle_keeps_the_length_and_rounds_to_45() {
        let start = (10.0, 20.0);
        let end = snap_angle_45(start, (110.0, 60.0));
        let length = (end.0 - start.0).hypot(end.1 - start.1);
        assert!((length - (100.0_f64.hypot(40.0))).abs() < 1e-6, "{end:?}");
        assert!(
            (end.1 - start.1).abs() < 1e-6,
            "a shallow vector snaps flat: {end:?}"
        );

        let diagonal = snap_angle_45(start, (110.0, 110.0));
        assert!((diagonal.0 - start.0 - diagonal.1 + start.1).abs() < 1e-6);
        assert_eq!(
            snap_angle_45(start, start),
            start,
            "a zero vector is unchanged"
        );
    }
}
