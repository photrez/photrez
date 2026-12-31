//! The input actions and the helpers they call: setting a tool, cancelling a
//! gesture, toggling the selection shape, and stepping the brush.

use super::*;

impl App {
    pub(crate) fn set_canvas_tool_action(
        &mut self,
        action: &SetCanvasTool,
        cx: &mut Context<Self>,
    ) {
        self.select_canvas_tool(action.0, cx);
    }

    pub(crate) fn cancel_canvas_gesture_action(
        &mut self,
        _: &CancelCanvasGesture,
        cx: &mut Context<Self>,
    ) {
        if self.cancel_canvas_cross_doc_drag(cx) {
            self.apply_canvas_cursor(None, cx);
            return;
        }
        // Any layer drag in flight ends here, and so does its hover timer.
        self.clear_layer_drag_and_hover(cx);
        let (
            brush_menu,
            context_menu,
            layer_menu,
            open_select,
            more_open,
            active_tool,
            stroke_popover,
            fill_popover,
            text_stroke_popover,
            open_menu,
            selection_flyout,
            layers_opacity,
        ) = {
            let state = self.state.read(cx);
            (
                state.brush_menu.is_some(),
                state.context_menu.is_some(),
                state.layer_context_menu.is_some(),
                state.open_select.is_some(),
                state.more_open,
                state.active_tool,
                state.stroke_popover_open,
                state.fill_popover_open,
                state.text_stroke_popover_open,
                state.open_menu.is_some(),
                state.selection_flyout_open,
                state.layers_opacity_open,
            )
        };
        if open_menu || selection_flyout {
            self.state.update(cx, |state, _| {
                state.open_menu = None;
                state.selection_flyout_open = false;
            });
            cx.notify();
            return;
        }
        if brush_menu {
            self.close_brush_menu(cx);
            return;
        }
        if layers_opacity {
            self.finish_slider_drag_if_any(cx);
            self.state
                .update(cx, |state, _| state.layers_opacity_open = false);
            cx.notify();
            return;
        }
        if context_menu {
            self.close_context_menu(cx);
            return;
        }
        if layer_menu {
            self.close_layer_context_menu(cx);
            return;
        }
        if active_tool == ToolId::Text && text_stroke_popover {
            self.close_text_stroke_popover(cx);
            return;
        }
        if active_tool == ToolId::Shape && fill_popover {
            // The gradient selectors live inside the popover: close them with it.
            if matches!(
                self.state.read(cx).open_select,
                Some("opt-gradient-type" | "opt-gradient-preset" | "opt-fill-mode")
            ) {
                self.state.update(cx, |state, _| state.open_select = None);
            }
            self.close_fill_popover(cx);
            return;
        }
        if active_tool == ToolId::Shape && stroke_popover {
            self.close_stroke_popover(cx);
            return;
        }
        if open_select {
            self.close_select(cx);
            return;
        }
        if more_open {
            self.state.update(cx, |state, _| state.more_open = false);
            cx.notify();
            return;
        }
        if self.state.read(cx).crop.ratio_open || self.state.read(cx).crop.unit_open {
            self.state.update(cx, |state, _| {
                state.crop.ratio_open = false;
                state.crop.unit_open = false;
            });
            cx.notify();
            return;
        }
        if self.state.read(cx).crop.edit.is_some() {
            self.state.update(cx, |state, _| state.crop.edit = None);
            cx.notify();
            return;
        }

        let move_idle = self.state.read(cx).active_tool == ToolId::Move
            && self.transform_drag.is_none()
            && self.group_transform_drag.is_none()
            && self.move_marquee.is_none()
            && !self.selection_edit_mode;
        if move_idle {
            let has_selection = !self.state.read(cx).selected_layers.is_empty();
            if has_selection {
                self.state.update(cx, |state, _| {
                    let paint_target = state
                        .layers
                        .iter()
                        .find(|row| row.id == state.selected_layer)
                        .and_then(|row| row.core_id.clone());
                    state.paint_target_core_id =
                        paint_target.or(state.paint_target_core_id.clone());
                    state.selected_layers.clear();
                    state.selected_layer = 0;
                    state.multi_bounds = None;
                });
                cx.notify();
            }
            return;
        }

        if active_tool == ToolId::Selection
            && !self.selection_edit_mode
            && self.pending_gesture.is_none()
            && self.selection_move_drag.is_none()
            && self.selection_resize_drag.is_none()
            && self.selection_rotation_drag.is_none()
            && self.committed_selection().is_some()
        {
            let _ = self.deselect(cx);
            cx.notify();
            return;
        }

        if active_tool == ToolId::Crop && self.cancel_crop_gesture(cx) {
            return;
        }
        self.cancel_canvas_gesture(cx);
        self.crop_straighten_document_id = None;
        self.selection_edit_mode = false;
    }

    pub(crate) fn toggle_chrome_action(&mut self, _: &ToggleChromeAction, cx: &mut Context<Self>) {
        self.state.update(cx, |state, _| {
            state.chrome_visible = !state.chrome_visible;
        });
        cx.notify();
    }

    pub(crate) fn toggle_selection_shape_action(
        &mut self,
        _: &ToggleSelectionShape,
        cx: &mut Context<Self>,
    ) {
        let next = match self.state.read(cx).selection_shape {
            SelectionShape::Rect => SelectionShape::Ellipse,
            SelectionShape::Ellipse => SelectionShape::Rect,
        };
        self.set_selection_shape(next, cx);
    }

    pub(crate) fn set_selection_shape(&mut self, shape: SelectionShape, cx: &mut Context<Self>) {
        if self.state.read(cx).selection_shape == shape {
            return;
        }
        self.state
            .update(cx, |state, _| state.selection_shape = shape);
        cx.notify();
    }

    pub(crate) fn decrease_brush_size_action(
        &mut self,
        _: &DecreaseBrushSize,
        cx: &mut Context<Self>,
    ) {
        self.step_brush(cx, -1.0, 0.0);
    }

    pub(crate) fn increase_brush_size_action(
        &mut self,
        _: &IncreaseBrushSize,
        cx: &mut Context<Self>,
    ) {
        self.step_brush(cx, 1.0, 0.0);
    }

    pub(crate) fn decrease_brush_hardness_action(
        &mut self,
        _: &DecreaseBrushHardness,
        cx: &mut Context<Self>,
    ) {
        self.step_brush(cx, 0.0, -1.0);
    }

    pub(crate) fn increase_brush_hardness_action(
        &mut self,
        _: &IncreaseBrushHardness,
        cx: &mut Context<Self>,
    ) {
        self.step_brush(cx, 0.0, 1.0);
    }

    /// Bracket steps from the paint-tool chain: size moves by ~10% of the
    /// current size (at least 1 px) and hardness by 0.1, only for the paint
    /// tools. The native eraser shares `brush_size`.
    pub(super) fn step_brush(
        &mut self,
        cx: &mut Context<Self>,
        size_direction: f64,
        hardness_direction: f64,
    ) {
        let tool = self.state.read(cx).active_tool;
        if !matches!(tool, ToolId::Brush | ToolId::Eraser) {
            return;
        }
        self.state.update(cx, |state, _| {
            let eraser = tool == ToolId::Eraser;
            if eraser {
                state.eraser_preset_index = usize::MAX;
            } else {
                state.brush_preset_index = usize::MAX;
            }
            if size_direction != 0.0 {
                let current = if eraser {
                    state.eraser.size
                } else {
                    state.brush.size
                };
                let step = (current * 0.1).round().max(1.0);
                let next = (current + size_direction * step).clamp(1.0, 2000.0);
                if eraser {
                    state.eraser.size = next;
                } else {
                    state.brush.size = next;
                }
            }
            if hardness_direction != 0.0 {
                if eraser {
                    state.eraser.hardness =
                        (state.eraser.hardness + hardness_direction * 0.1).clamp(0.0, 1.0);
                } else {
                    state.brush.hardness =
                        (state.brush.hardness + hardness_direction * 0.1).clamp(0.0, 1.0);
                }
            }
        });
        self.refresh_brush_ring(None, cx);
        cx.notify();
    }

    pub(crate) fn select_canvas_tool(&mut self, tool: ToolId, cx: &mut Context<Self>) {
        self.commit_num_field(cx);
        if tool != ToolId::Text && self.state.read(cx).text_edit.is_some() {
            // A refused commit keeps the draft and the Text tool: switching
            // anyway would leave keyboard/canvas input routed to the text
            // session under a Brush (or other) active tool.
            if let Err(error) = self.commit_text_edit(cx) {
                self.set_status_error(Some(error), cx);
                return;
            }
        }
        self.cancel_canvas_gesture(cx);
        self.clear_brush_anchor();
        self.crop_straighten_document_id = None;
        self.selection_edit_mode = false;
        // Entering Crop with no pending frame opens the default frame
        // over the whole page (the crop overlay renders as soon as the tool arms).
        let seed_crop = if tool == ToolId::Crop && self.state.read(cx).crop.rect.is_none() {
            self.active_document_size().ok()
        } else {
            None
        };
        self.state.update(cx, |state, _| {
            state.active_tool = tool;
            state.more_open = false;
            state.open_select = None;
            state.brush_menu = None;
            state.context_menu = None;
            state.layer_context_menu = None;
            state.selection_flyout_open = false;
            state.stroke_popover_open = false;
            state.fill_popover_open = false;
            state.text_stroke_popover_open = false;
            state.crop.ratio_open = false;
            state.crop.unit_open = false;
            state.crop.edit = None;
            if tool != ToolId::Crop {
                state.crop.rect = None;
                state.crop.hidden_preview = None;
                state.crop.history.clear();
                state.crop.redo.clear();
                state.crop.offset = (0.0, 0.0);
                state.crop.rotation = 0.0;
            } else if let Some((doc_w, doc_h)) = seed_crop {
                state.crop.rect = Some([0.0, 0.0, doc_w, doc_h]);
                state.crop.hidden_preview = None;
                state.crop.history.clear();
                state.crop.redo.clear();
                state.crop.offset = (0.0, 0.0);
                state.crop.rotation = 0.0;
            }
            state.selection_drag = None;
        });
        self.reset_font_preview(cx);
        self.refresh_smart_text_size(cx);
        self.sync_hover_cursor(None, cx);
        cx.notify();
    }
}
