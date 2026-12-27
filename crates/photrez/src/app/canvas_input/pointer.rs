use super::*;

fn crop_pointer_screen_point(screen: (f64, f64)) -> Point<Pixels> {
    gpui_kit::point(gpui_kit::px(screen.0 as f32), gpui_kit::px(screen.1 as f32))
}

/// The live gradient badge, snapped only while Shift is held; the gesture keeps the raw end.
fn gradient_badge_for(
    start: (f64, f64),
    last: (f64, f64),
    shift: bool,
    screen: (f64, f64),
) -> crate::state::GradientBadge {
    let end = if shift {
        snap_angle_45(start, last)
    } else {
        last
    };
    let dx = end.0 - start.0;
    let dy = end.1 - start.1;
    let distance = (dx * dx + dy * dy).sqrt().round();
    let degrees = (dy.atan2(dx).to_degrees() + 360.0) % 360.0;
    crate::state::GradientBadge {
        x: screen.0 as f32,
        y: screen.1 as f32,
        distance,
        angle: (degrees * 10.0).round() / 10.0,
    }
}

impl App {
    pub(crate) fn update_crop_drag_at(
        &mut self,
        position: Point<Pixels>,
        shift: bool,
        alt: bool,
        bounds: &Rc<Cell<Option<Bounds<Pixels>>>>,
        doc_size: (u32, u32),
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(drag) = self.crop_drag.clone() else {
            return false;
        };
        let camera = self.active_camera();
        let Some((x, y)) = canvas_doc_coords_free(position, bounds, doc_size, camera) else {
            return true;
        };
        let (mode, ratio, snap_enabled) = {
            let state = self.state.read(cx);
            (
                state.crop.mode,
                crate::app::crop::crop_resize_ratio(state),
                state.snap_enabled,
            )
        };
        let snap_zoom = bounds
            .get()
            .and_then(|viewport| {
                crate::display::canvas_bridge::camera_placement(
                    viewport.size.width.into(),
                    viewport.size.height.into(),
                    doc_size.0 as f32,
                    doc_size.1 as f32,
                    camera,
                )
            })
            .map(|(_, _, page_width, _)| f64::from(page_width) / f64::from(doc_size.0))
            .filter(|zoom| zoom.is_finite() && *zoom > 0.0)
            .unwrap_or(1.0)
            .max(0.01);
        let zoom = self
            .effective_camera()
            .map(|camera| f64::from(camera.zoom))
            .unwrap_or(1.0);
        let mut update = crate::app::crop::crop_drag_update(
            &drag,
            crate::app::crop::CropDragInput {
                doc: (x, y),
                screen: (f64::from(position.x), f64::from(position.y)),
                mode,
                ratio,
                zoom,
                doc_size: self.active_document_size().unwrap_or((1.0, 1.0)),
                shift,
                alt,
            },
        );
        self.snap_guides.clear();
        if drag.interaction == crate::crop_geometry::CropInteraction::Classic
            && !drag.rotate
            && !alt
            && snap_enabled
            && let Some(targets) = drag.snap_targets.as_deref()
        {
            let (frame, guides) = crate::crop_geometry::snap_classic_crop(
                update.frame,
                drag.handle,
                targets,
                12.0 / snap_zoom,
            );
            update.frame = frame;
            self.snap_guides = guides
                .into_iter()
                .map(|(vertical, position)| {
                    crate::display::canvas_bridge::SmartGuide::axis(
                        vertical,
                        position,
                        crate::display::canvas_bridge::SmartGuideKind::Canvas,
                    )
                })
                .collect();
        }
        self.state.update(cx, |state, _| {
            crate::app::crop::restore_crop_snapshot(state, update)
        });
        cx.notify();
        true
    }

    fn pointer_doc_coords(
        &self,
        position: Point<Pixels>,
        bounds: &Rc<Cell<Option<Bounds<Pixels>>>>,
        doc_size: (u32, u32),
    ) -> Option<(f64, f64)> {
        let camera = self.active_camera();
        let active_free_drag = self.pending_gesture.is_some() || self.input.has_active_brush();
        if active_free_drag {
            canvas_doc_coords_free(position, bounds, doc_size, camera)
        } else {
            canvas_doc_coords(position, bounds, doc_size, camera)
        }
    }

    /// Start a Shape-tool transform on the selected shape's handles or frame.
    fn begin_shape_transform_at(&mut self, point: (f64, f64), cx: &mut Context<Self>) -> bool {
        let shape_selected = self.selected_layer_for_cursor(cx).is_ok_and(|(_, layer)| {
            matches!(
                layer.layer_type,
                photrez_core::document::content::LayerType::Shape
            )
        });
        if !shape_selected {
            return false;
        }
        let zoom = self
            .effective_camera()
            .map(|camera| f64::from(camera.zoom))
            .unwrap_or(1.0);
        self.begin_transform_drag(point, zoom, cx)
    }

    pub(crate) fn canvas_pointer_down(
        &mut self,
        event: &MouseDownEvent,
        bounds: &Rc<Cell<Option<Bounds<Pixels>>>>,
        doc_size: (u32, u32),
        cx: &mut Context<Self>,
    ) {
        #[cfg(feature = "input-measurement")]
        let down_at = std::time::Instant::now();
        self.commit_num_field(cx);
        self.crop_commit_edit(cx);
        let overlay_owns_canvas = {
            let state = self.state.read(cx);
            state.open_menu.is_some()
                || state.context_menu.is_some()
                || state.layer_context_menu.is_some()
                || state.selection_flyout_open
                || state.active_dialog.is_some()
                || state.loading.is_some()
        };
        if overlay_owns_canvas {
            return;
        }
        // An inline rename dismisses on this press and the press paints nothing.
        if self
            .panels_at_press
            .is_some_and(|panels| panels.rename_was_open())
        {
            self.commit_rename_layer_reporting(cx);
            return;
        }
        if self.state.read(cx).color_picker.is_some() {
            if self.begin_pan(event, cx) {
                return;
            }
            if event.button == gpui_kit::MouseButton::Left
                && let Some((x, y)) =
                    canvas_doc_coords(event.position, bounds, doc_size, self.active_camera())
            {
                self.picker_canvas_sampling = true;
                self.sample_color_picker_at(x, y, cx);
            }
            return;
        }
        let (ratio_open, unit_open) = {
            let state = self.state.read(cx);
            (state.crop.ratio_open, state.crop.unit_open)
        };
        if ratio_open || unit_open {
            let inside = {
                let state = self.state.read(cx);
                let panel = if ratio_open {
                    state.bounds.crop_ratio.get()
                } else {
                    state.bounds.crop_unit.get()
                };
                panel.is_some_and(|bounds| bounds.contains(&event.position))
            };
            if !inside {
                self.state.update(cx, |state, _| {
                    state.crop.ratio_open = false;
                    state.crop.unit_open = false;
                });
                cx.notify();
            }
            return;
        }
        if self.state.read(cx).open_select.is_some() {
            let inside = self
                .state
                .read(cx)
                .bounds
                .select_panel
                .get()
                .map(|bounds| bounds.contains(&event.position))
                .unwrap_or(false);
            if !inside {
                self.close_select(cx);
            }
            return;
        }
        if self.state.read(cx).stroke_popover_open {
            let inside = self
                .state
                .read(cx)
                .bounds
                .stroke_panel
                .get()
                .map(|bounds| bounds.contains(&event.position))
                .unwrap_or(false);
            if !inside {
                self.close_stroke_popover(cx);
            }
            return;
        }
        if self.state.read(cx).fill_popover_open {
            let inside = self
                .state
                .read(cx)
                .bounds
                .fill_panel
                .get()
                .map(|bounds| bounds.contains(&event.position))
                .unwrap_or(false);
            if !inside {
                self.close_fill_popover(cx);
            }
            return;
        }
        if self.state.read(cx).text_stroke_popover_open {
            let inside = self
                .state
                .read(cx)
                .bounds
                .text_stroke_panel
                .get()
                .map(|bounds| bounds.contains(&event.position))
                .unwrap_or(false);
            if !inside {
                self.close_text_stroke_popover(cx);
            }
            return;
        }
        if self.state.read(cx).layers_opacity_open {
            // Reaching the canvas dismisses the popover without painting.
            self.finish_slider_drag_if_any(cx);
            self.state
                .update(cx, |state, _| state.layers_opacity_open = false);
            cx.notify();
            return;
        }
        if self.state.read(cx).more_open {
            // A press outside the panel dismisses it; inside belongs to its rows.
            let published = self.state.read(cx).bounds.more_panel.get();
            if let Some(bounds) = published {
                if !bounds.contains(&event.position) {
                    self.state.update(cx, |state, _| state.more_open = false);
                    cx.notify();
                }
                return;
            }
        }
        if self.state.read(cx).brush_menu.is_some() {
            // Reaching the canvas closes the menu without painting.
            self.close_brush_menu(cx);
            return;
        }
        if self.begin_pan(event, cx) {
            return;
        }
        if event.button == gpui_kit::MouseButton::Left {
            let camera = self.active_camera();
            if let Some(point) = canvas_doc_coords_free(event.position, bounds, doc_size, camera)
                && (self.selection_resize_start(point, cx)
                    || self.selection_rotate_start(point, cx)
                    || (event.click_count < 2 && self.selection_move_start(point, cx)))
            {
                return;
            }
        }
        if event.button == gpui_kit::MouseButton::Right
            && event.modifiers.alt
            && matches!(
                self.state.read(cx).active_tool,
                ToolId::Brush | ToolId::Eraser
            )
        {
            let (eraser, size, hardness) = {
                let state = self.state.read(cx);
                if state.active_tool == ToolId::Eraser {
                    (true, state.eraser.size, state.eraser.hardness)
                } else {
                    (false, state.brush.size, state.brush.hardness)
                }
            };
            self.brush_adjust = Some(BrushAdjust {
                eraser,
                start_size: size,
                start_hardness: hardness,
                start_screen: (f32::from(event.position.x), f32::from(event.position.y)),
            });
            self.state.update(cx, |state, _| {
                if eraser {
                    state.eraser_preset_index = usize::MAX;
                } else {
                    state.brush_preset_index = usize::MAX;
                }
            });
            return;
        }
        if event.button == gpui_kit::MouseButton::Right {
            // The brush menu owns right-click for paint tools; the canvas menu skips them.
            if matches!(
                self.state.read(cx).active_tool,
                ToolId::Brush | ToolId::Eraser
            ) {
                self.open_brush_menu(f32::from(event.position.x), f32::from(event.position.y), cx);
            } else {
                self.state.update(cx, |state, _| {
                    state.context_menu =
                        Some((f32::from(event.position.x), f32::from(event.position.y)));
                });
                cx.notify();
            }
            return;
        }
        if event.button != gpui_kit::MouseButton::Left {
            return;
        }
        let camera = self.active_camera();
        let tool = self.state.read(cx).active_tool;
        let free_mapped = canvas_doc_coords_free(event.position, bounds, doc_size, camera);
        let contained_mapped = canvas_doc_coords(event.position, bounds, doc_size, camera);
        let crop_free_hit = if tool == ToolId::Crop && contained_mapped.is_none() {
            let zoom = self
                .effective_camera()
                .map(|camera| f64::from(camera.zoom))
                .unwrap_or(1.0);
            let state = self.state.read(cx);
            state.crop.rect.and_then(|rect| {
                free_mapped.filter(|&(x, y)| {
                    App::crop_pointer_target_at(
                        (x, y),
                        rect,
                        zoom,
                        state.crop.interaction,
                        state.crop.rotation,
                    )
                    .is_some()
                })
            })
        } else {
            None
        };
        let mapped = match tool {
            ToolId::Move => free_mapped,
            ToolId::Crop => contained_mapped.or(crop_free_hit),
            // Gradient and Selection may start on the pasteboard.
            ToolId::Gradient => free_mapped,
            ToolId::Selection => free_mapped.map(|(x, y)| {
                (
                    x.clamp(0.0, f64::from(doc_size.0.saturating_sub(1))),
                    y.clamp(0.0, f64::from(doc_size.1.saturating_sub(1))),
                )
            }),
            _ => contained_mapped,
        };
        if tool == ToolId::Crop
            && contained_mapped.is_none()
            && crop_free_hit.is_none()
            && let Some((x, y)) = free_mapped
        {
            let (interaction, snapshot) = {
                let state = self.state.read(cx);
                (
                    state.crop.interaction,
                    crate::app::crop::crop_snapshot(state),
                )
            };
            if interaction == crate::crop_geometry::CropInteraction::Classic {
                if let Some(snapshot) = snapshot {
                    let screen = (f64::from(event.position.x), f64::from(event.position.y));
                    self.pending_gesture = Some(PendingGesture {
                        tool: ToolId::Crop,
                        start: (x, y),
                        last: (x, y),
                        start_screen: screen,
                        last_screen: screen,
                        crop_start: Some(snapshot),
                        crop_pasteboard: true,
                        crop_replacement_started: false,
                        crop_modern_create: false,
                        crop_modern_drag_started: false,
                        crop_modern_preview: None,
                        crop_snap_targets: None,
                        shift: event.modifiers.shift,
                        alt: event.modifiers.alt,
                    });
                }
            } else {
                let screen = (f64::from(event.position.x), f64::from(event.position.y));
                self.pending_gesture = Some(PendingGesture {
                    tool: ToolId::Crop,
                    start: (x, y),
                    last: (x, y),
                    start_screen: screen,
                    last_screen: screen,
                    crop_start: snapshot,
                    crop_pasteboard: true,
                    crop_replacement_started: false,
                    crop_modern_create: true,
                    crop_modern_drag_started: false,
                    crop_modern_preview: None,
                    crop_snap_targets: crate::app::crop::crop_snap_targets(self),
                    shift: event.modifiers.shift,
                    alt: event.modifiers.alt,
                });
            }
            return;
        }
        if let Some(session) = self.state.read(cx).text_edit.clone() {
            let inside_editor = free_mapped.is_some_and(|(x, y)| {
                // Hit tests use the live camera zoom; `display_scale` clamps to 1.
                let zoom = self
                    .effective_camera()
                    .map(|camera| f64::from(camera.zoom))
                    .unwrap_or(1.0)
                    .max(f64::EPSILON);
                let min_box = 24.0 / zoom;
                let width = f64::from(session.preview.0).max(min_box);
                let height = f64::from(session.preview.1).max(min_box);
                x >= session.doc_x
                    && x <= session.doc_x + width
                    && y >= session.doc_y
                    && y <= session.doc_y + height
            });
            if !inside_editor {
                let _ = self.commit_text_edit(cx);
            }
            return;
        }
        if tool == ToolId::Shape
            && mapped.is_none()
            && let Some(point) = free_mapped
            && self.begin_shape_transform_at(point, cx)
        {
            return;
        }
        let Some((x, y)) = mapped else {
            return;
        };
        // The Text tool re-edits the text layer under the pointer instead of stacking another.
        if tool == ToolId::Text
            && let Some(core_id) = self.layer_hit_at(x, y)
            && let Some(layer) = self.text_layer_for_edit(&core_id)
            && let Some(data) = layer.text_data.clone()
        {
            self.move_auto_select_click(x, y, false, cx);
            self.begin_text_edit_existing(
                layer.id.clone(),
                layer.transform.x,
                layer.transform.y,
                data,
                cx,
            );
            return;
        }
        if event.click_count >= 2
            && !matches!(tool, ToolId::Brush | ToolId::Eraser | ToolId::Crop)
            && let Some(core_id) = self.layer_hit_at(x, y)
            && let Some(layer) = self.text_layer_for_edit(&core_id)
            && let Some(text_data) = layer.text_data.clone()
        {
            self.move_auto_select_click(x, y, false, cx);
            self.select_canvas_tool(ToolId::Text, cx);
            self.begin_text_edit_existing_selected(
                layer.id.clone(),
                layer.transform.x,
                layer.transform.y,
                text_data,
                cx,
            );
            return;
        }
        if event.click_count >= 2
            && !matches!(
                tool,
                ToolId::Brush | ToolId::Eraser | ToolId::Crop | ToolId::Text
            )
            && self.layer_hit_at(x, y).is_none()
        {
            self.fit_to_screen(cx);
            return;
        }
        if tool == ToolId::Crop
            && let Some(rect) = self.state.read(cx).crop.rect
        {
            let zoom = self
                .effective_camera()
                .map(|camera| camera.zoom as f64)
                .unwrap_or(1.0);
            let (target, start_snapshot, interaction) = {
                let state = self.state.read(cx);
                (
                    App::crop_pointer_target_at(
                        (x, y),
                        rect,
                        zoom,
                        state.crop.interaction,
                        state.crop.rotation,
                    ),
                    crate::crop_geometry::CropSnapshot {
                        frame: rect,
                        offset: state.crop.offset,
                        rotation: state.crop.rotation,
                    },
                    state.crop.interaction,
                )
            };
            if event.click_count >= 2
                && self.crop_drag.is_none()
                && self.pending_gesture.is_none()
                && target == Some(crate::app::crop::CropPointerTarget::Move)
            {
                match self.apply_crop(cx) {
                    Ok(()) => self.set_status_error(None, cx),
                    Err(error) => self.show_action_error(format!("Crop: {error}"), cx),
                }
                return;
            }
            if let Some(target) = target {
                let snap_targets = if interaction == crate::crop_geometry::CropInteraction::Classic
                {
                    crate::app::crop::crop_snap_targets(self).map(std::rc::Rc::new)
                } else {
                    None
                };
                self.snap_guides.clear();
                self.crop_drag = Some(crate::app::crop::CropDrag {
                    handle: match target {
                        crate::app::crop::CropPointerTarget::Resize(handle) => Some(handle),
                        crate::app::crop::CropPointerTarget::Move
                        | crate::app::crop::CropPointerTarget::Rotate => None,
                    },
                    rotate: target == crate::app::crop::CropPointerTarget::Rotate,
                    start_snapshot,
                    start_doc: (x, y),
                    start_screen: (f64::from(event.position.x), f64::from(event.position.y)),
                    interaction,
                    snap_targets,
                });
                return;
            }
        }
        match tool {
            ToolId::Brush | ToolId::Eraser => {
                // A held Alt samples the composite instead of painting; the stroke never starts.
                if event.modifiers.alt {
                    self.alt_sampling = true;
                    self.sample_eyedropper(x, y, cx);
                    return;
                }
                self.alt_sampling = false;
                if self.begin_brush(x, y, tool, event.modifiers.shift, cx) {
                    self.brush_stroke_start_screen =
                        Some((f32::from(event.position.x), f32::from(event.position.y)));
                    self.brush_axis_lock = None;
                    #[cfg(feature = "input-measurement")]
                    self.measurement.accepted_down(down_at);
                    if let Err(error) = self.push_brush_preview(cx) {
                        eprintln!("photrez: brush preview failed: {error}");
                    }
                }
            }
            ToolId::PaintBucket => self.fill_bucket(x, y, cx),
            ToolId::Eyedropper => {
                self.alt_sampling = true;
                self.sample_eyedropper(x, y, cx);
            }
            ToolId::Move => {
                let modify = event.modifiers.shift
                    || crate::input_policy::secondary(&event.modifiers, cfg!(target_os = "macos"));
                // The live zoom drives both the priority query and the drag start.
                let handle_zoom = self
                    .effective_camera()
                    .map(|camera| f64::from(camera.zoom))
                    .unwrap_or(1.0);
                let active_handle = if !modify && self.state.read(cx).show_transform_controls {
                    self.active_frame_handle_at((x, y), handle_zoom, cx)
                } else {
                    None
                };
                // Alt auto-selects first, but a resize/rotate handle keeps its layer.
                let on_move_handle = match active_handle {
                    Some(handle) => handle == crate::app::transform_geometry::Handle::Move,
                    None => self.layer_hit_at(x, y).is_some(),
                };
                if event.modifiers.alt && on_move_handle && self.state.read(cx).move_auto_select {
                    self.move_auto_select_click(x, y, false, cx);
                }
                let alt_duplicate = event.modifiers.alt && on_move_handle;
                if active_handle
                    .is_some_and(|handle| handle != crate::app::transform_geometry::Handle::Move)
                    && self.begin_transform_drag((x, y), handle_zoom, cx)
                {
                    return;
                }
                if !alt_duplicate
                    && self.state.read(cx).move_auto_select
                    && self.move_auto_select_click(x, y, modify, cx)
                {
                    return;
                }
                if self.begin_transform_drag((x, y), handle_zoom, cx) {
                    if alt_duplicate {
                        self.mark_active_transform_alt_duplicate();
                    }
                    return;
                }
                // A miss starts the marquee; a Background-only page keeps its selection.
                let on_pasteboard = contained_mapped.is_none();
                if self.layer_hit_at(x, y).is_none()
                    && (on_pasteboard || self.has_selectable_layer())
                {
                    let screen = (f32::from(event.position.x), f32::from(event.position.y));
                    self.begin_move_marquee((x, y), screen, modify, cx);
                }
            }
            ToolId::Selection | ToolId::Crop | ToolId::Shape | ToolId::Gradient | ToolId::Text => {
                if tool == ToolId::Gradient && self.maybe_prompt_rasterize_for_paint(cx) {
                    return;
                }
                let (crop_start, crop_modern_create) = if tool == ToolId::Crop {
                    let state = self.state.read(cx);
                    (
                        crate::app::crop::crop_snapshot(state),
                        state.crop.interaction == crate::crop_geometry::CropInteraction::Modern,
                    )
                } else {
                    (None, false)
                };
                let crop_snap_targets = if crop_modern_create {
                    crate::app::crop::crop_snap_targets(self)
                } else {
                    None
                };
                if tool == ToolId::Shape && self.begin_shape_transform_at((x, y), cx) {
                    return;
                }
                self.pending_gesture = Some(PendingGesture {
                    tool,
                    start: (x, y),
                    last: (x, y),
                    start_screen: (f64::from(event.position.x), f64::from(event.position.y)),
                    last_screen: (f64::from(event.position.x), f64::from(event.position.y)),
                    crop_start,
                    crop_pasteboard: false,
                    crop_replacement_started: false,
                    crop_modern_create,
                    crop_modern_drag_started: false,
                    crop_modern_preview: None,
                    crop_snap_targets,
                    shift: event.modifiers.shift,
                    alt: event.modifiers.alt,
                });
            }
        }
    }

    pub(crate) fn canvas_pointer_move(
        &mut self,
        event: &MouseMoveEvent,
        bounds: &Rc<Cell<Option<Bounds<Pixels>>>>,
        doc_size: (u32, u32),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.pointer_alt = event.modifiers.alt;
        self.pointer_modify = event.modifiers.shift
            || crate::input_policy::secondary(&event.modifiers, cfg!(target_os = "macos"));
        if self.update_pan(event, cx) {
            return;
        }
        if self.text_edit_drag_anchor.is_some() {
            // The drag keeps extending after the pointer leaves the editor box.
            self.text_edit_pointer_move(event.position, cx);
            return;
        }
        if self.selection_move_drag.is_some() {
            let camera = self.active_camera();
            if let Some(point) = canvas_doc_coords_free(event.position, bounds, doc_size, camera) {
                self.selection_move_update(point, cx);
            }
            self.track_edge_scroll(event.position, cx);
            return;
        }
        if self.selection_resize_drag.is_some() {
            let camera = self.active_camera();
            if let Some(point) = canvas_doc_coords_free(event.position, bounds, doc_size, camera) {
                self.selection_resize_update(point, cx);
            }
            self.track_edge_scroll(event.position, cx);
            return;
        }
        if self.selection_rotation_drag.is_some() {
            let camera = self.active_camera();
            if let Some(point) = canvas_doc_coords_free(event.position, bounds, doc_size, camera) {
                self.selection_rotate_update(point, event.modifiers.shift, cx);
            }
            return;
        }
        if self.move_marquee.is_some() {
            let camera = self.active_camera();
            if let Some((x, y)) = canvas_doc_coords_free(event.position, bounds, doc_size, camera) {
                self.update_move_marquee(
                    (x, y),
                    (f32::from(event.position.x), f32::from(event.position.y)),
                    cx,
                );
            }
            self.track_edge_scroll(event.position, cx);
            return;
        }
        if let Some(adjust) = self.brush_adjust {
            let dx = f32::from(event.position.x) - adjust.start_screen.0;
            let dy = adjust.start_screen.1 - f32::from(event.position.y);
            let size = (adjust.start_size * (1.0 + f64::from(dx) * 0.005))
                .round()
                .clamp(1.0, 2000.0);
            let hardness = (adjust.start_hardness + f64::from(dy) * 0.004).clamp(0.0, 1.0);
            self.state.update(cx, |state, _| {
                if adjust.eraser {
                    state.eraser.size = size;
                    state.eraser.hardness = hardness;
                } else {
                    state.brush.size = size;
                    state.brush.hardness = hardness;
                }
                state.hud = Some(crate::state::HudInfo {
                    mode: crate::state::HudMode::Brush,
                    x: f32::from(event.position.x),
                    y: f32::from(event.position.y),
                    a: size,
                    b: hardness * 100.0,
                    scale_percent: 0.0,
                    snap: false,
                });
            });
            self.refresh_brush_ring(cx);
            cx.notify();
            return;
        }
        if self.transform_drag.is_some() || self.group_transform_drag.is_some() {
            let camera = self.active_camera();
            let Some((x, y)) = canvas_doc_coords_free(event.position, bounds, doc_size, camera)
            else {
                return;
            };
            let modifiers = event.modifiers;
            self.queue_transform_drag_update(
                TransformDragUpdate {
                    point: (x, y),
                    screen: (f32::from(event.position.x), f32::from(event.position.y)),
                    shift: modifiers.shift,
                    alt: modifiers.alt,
                    bypass_snap: modifiers.control || modifiers.alt,
                },
                window,
                cx,
            );
            self.track_edge_scroll(event.position, cx);
            return;
        }
        if self.update_crop_drag_at(
            event.position,
            event.modifiers.shift,
            event.modifiers.alt,
            bounds,
            doc_size,
            cx,
        ) {
            self.track_edge_scroll(event.position, cx);
            return;
        }
        if self.picker_canvas_sampling {
            if self.state.read(cx).color_picker.is_some() {
                let camera = self.active_camera();
                if let Some((x, y)) = canvas_doc_coords(event.position, bounds, doc_size, camera) {
                    self.sample_color_picker_at(x, y, cx);
                }
            }
            return;
        }
        if self.alt_sampling {
            let camera = self.active_camera();
            if let Some((x, y)) = canvas_doc_coords(event.position, bounds, doc_size, camera) {
                self.sample_eyedropper(x, y, cx);
            }
            return;
        }
        let camera = self.active_camera();
        let mapped = self.pointer_doc_coords(event.position, bounds, doc_size);
        let Some((x, y)) = mapped else {
            return;
        };
        let snap_zoom = bounds
            .get()
            .and_then(|viewport| {
                crate::display::canvas_bridge::camera_placement(
                    viewport.size.width.into(),
                    viewport.size.height.into(),
                    doc_size.0 as f32,
                    doc_size.1 as f32,
                    camera,
                )
            })
            .map(|(_, _, page_width, _)| f64::from(page_width) / f64::from(doc_size.0))
            .filter(|zoom| zoom.is_finite() && *zoom > 0.0)
            .unwrap_or(1.0)
            .max(0.01);
        let mut gradient_badge = None;
        if let Some(pending) = self.pending_gesture.as_mut() {
            pending.last = (x, y);
            pending.last_screen = (f64::from(event.position.x), f64::from(event.position.y));
            if matches!(pending.tool, ToolId::Shape | ToolId::Selection) {
                pending.shift = event.modifiers.shift;
                pending.alt = event.modifiers.alt;
            }
            if pending.tool == ToolId::Gradient {
                pending.shift = event.modifiers.shift;
            }
            if pending.crop_modern_create {
                if let Some(start) = canvas_doc_coords_free(
                    crop_pointer_screen_point(pending.start_screen),
                    bounds,
                    doc_size,
                    camera,
                ) {
                    pending.start = start;
                }
                if !pending.crop_modern_drag_started {
                    if !modern_crop_drag_started(pending) {
                        return;
                    }
                    pending.crop_modern_drag_started = true;
                }
            } else if pending.crop_pasteboard && !crop_replacement_drag_started(pending) {
                return;
            }
            if pending.crop_pasteboard
                && !pending.crop_modern_create
                && (pending.last.0 == pending.start.0 || pending.last.1 == pending.start.1)
            {
                return;
            }
            if pending.crop_pasteboard && !pending.crop_modern_create {
                pending.crop_replacement_started = true;
            }
            if pending.tool == ToolId::Gradient {
                gradient_badge = Some(gradient_badge_for(
                    pending.start,
                    pending.last,
                    pending.shift,
                    pending.last_screen,
                ));
            }
            let preview = if pending.crop_modern_create {
                let mut preview = [
                    pending.start.0.min(pending.last.0),
                    pending.start.1.min(pending.last.1),
                    (pending.last.0 - pending.start.0).abs(),
                    (pending.last.1 - pending.start.1).abs(),
                ];
                let guides = if event.modifiers.alt || !self.state.read(cx).snap_enabled {
                    Vec::new()
                } else if let Some(targets) = &pending.crop_snap_targets {
                    let Some(viewport) = bounds.get() else {
                        return;
                    };
                    let viewport_doc_origin = (
                        (pending.start_screen.0 - f64::from(viewport.origin.x)) / snap_zoom
                            - pending.start.0,
                        (pending.start_screen.1 - f64::from(viewport.origin.y)) / snap_zoom
                            - pending.start.1,
                    );
                    let mut snap_preview = preview;
                    snap_preview[0] += viewport_doc_origin.0;
                    snap_preview[1] += viewport_doc_origin.1;
                    let (snapped, guides) = crate::crop_geometry::snap_crop_creation(
                        snap_preview,
                        targets,
                        12.0 / snap_zoom,
                    );
                    preview = snapped;
                    preview[0] -= viewport_doc_origin.0;
                    preview[1] -= viewport_doc_origin.1;
                    guides
                } else {
                    Vec::new()
                };
                self.snap_guides = guides
                    .into_iter()
                    .map(|(vertical, position)| {
                        crate::display::canvas_bridge::SmartGuide::axis(
                            vertical,
                            position,
                            crate::display::canvas_bridge::SmartGuideKind::Canvas,
                        )
                    })
                    .collect();
                pending.crop_modern_preview = Some(preview);
                preview
            } else if pending.tool == ToolId::Crop {
                let state = self.state.read(cx);
                crate::crop_geometry::drag_create(
                    pending.start,
                    pending.last,
                    (!pending.crop_pasteboard)
                        .then(|| crate::app::crop::crop_resize_ratio(state))
                        .flatten(),
                )
            } else {
                let rect = gesture_rect(pending);
                let (x, y, width, height) = if pending.tool == ToolId::Selection {
                    clamp_selection_rect(rect, f64::from(doc_size.0), f64::from(doc_size.1))
                } else {
                    rect
                };
                [x, y, width, height]
            };
            match pending.tool {
                ToolId::Selection => {
                    self.state.update(cx, |state, _| {
                        state.selection_drag = Some(crate::state::SelectionDragPreview {
                            rect: preview,
                            angle: 0.0,
                            ellipse: state.selection_shape == crate::state::SelectionShape::Ellipse,
                        });
                    });
                    cx.notify();
                }
                ToolId::Crop => {
                    let classic_crop_pasteboard =
                        pending.crop_pasteboard && !pending.crop_modern_create;
                    if !pending.crop_modern_create {
                        self.state.update(cx, |state, _| {
                            state.crop.rect = Some(preview);
                            if classic_crop_pasteboard {
                                state.crop.hidden_preview = None;
                                state.crop.rotation = 0.0;
                            }
                        });
                    }
                    cx.notify();
                }
                ToolId::Shape | ToolId::Text | ToolId::Gradient => cx.notify(),
                _ => {}
            }
            if let Some(badge) = gradient_badge {
                self.state
                    .update(cx, |state, _| state.gradient_badge = Some(badge));
            }
            self.track_edge_scroll(event.position, cx);
            return;
        }
        if !self.input.has_active_brush() {
            return;
        }
        let (x, y) = self.brush_axis_point(
            event.modifiers.shift,
            Some((f32::from(event.position.x), f32::from(event.position.y))),
            x,
            y,
        );
        let (smooth_x, smooth_y) = self.paint_smoother.add(x, y);
        let produced = self
            .brush_local_point(smooth_x, smooth_y)
            .map(|(local_x, local_y)| self.input.update_brush(local_x, local_y))
            .unwrap_or(0);
        if produced > 0 {
            self.stamp_active_brush(produced);
            self.queue_brush_preview(window, cx);
            cx.notify();
        }
        self.track_edge_scroll(event.position, cx);
    }

    /// Re-derive the brush ring after a size or hover change without a pointer move.
    pub(crate) fn refresh_brush_ring(&mut self, cx: &mut Context<Self>) {
        let tool = self.state.read(cx).active_tool;
        if !matches!(tool, ToolId::Brush | ToolId::Eraser) {
            return;
        }
        let policy = self.canvas_cursor_policy(cx);
        let ring = self.brush_ring_for_overlay(cx);
        let visible = ring.is_some();
        let hide = visible && policy == CursorPolicy::SystemDefault;
        crate::app::cursor::set_brush_hidden(hide);
        let native =
            ring.is_some_and(|ring| crate::app::ring_overlay::show(ring, self.window_scale));
        if native != self.native_ring_active {
            self.native_ring_active = native;
            cx.notify();
        } else if !native && visible {
            cx.notify();
        }
        if !visible {
            crate::app::ring_overlay::hide();
            self.native_ring_active = false;
        }
    }

    pub(crate) fn canvas_hover(
        &mut self,
        event: &MouseMoveEvent,
        bounds: &Rc<Cell<Option<Bounds<Pixels>>>>,
        doc_size: (u32, u32),
        cx: &mut Context<Self>,
    ) {
        let _ = bounds;
        let _ = doc_size;
        self.hover_pos = Some(event.position);
        self.pointer_alt = event.modifiers.alt;
        self.pointer_modify = event.modifiers.shift
            || crate::input_policy::secondary(&event.modifiers, cfg!(target_os = "macos"));
        let tool = self.state.read(cx).active_tool;
        let effective_tool = if self.state.read(cx).color_picker.is_some()
            || (self.pointer_alt
                && self.brush_adjust.is_none()
                && matches!(tool, ToolId::Brush | ToolId::Eraser))
        {
            ToolId::Eyedropper
        } else {
            tool
        };
        let policy = self.canvas_cursor_policy(cx);
        let shape_rotates = effective_tool == ToolId::Shape
            && self.selected_layer_for_cursor(cx).is_ok_and(|(_, layer)| {
                matches!(
                    layer.layer_type,
                    photrez_core::document::content::LayerType::Shape
                )
            });
        let selection_rotates = effective_tool == ToolId::Selection
            && (policy == CursorPolicy::Rotate || self.selection_rotation_drag.is_some());
        let rotate_tool = (effective_tool == ToolId::Crop
            && self.state.read(cx).crop.rect.is_some())
            || effective_tool == ToolId::Move
            || effective_tool == ToolId::Selection
            || shape_rotates;
        let rotate = rotate_tool
            && ((matches!(effective_tool, ToolId::Crop | ToolId::Move | ToolId::Shape)
                && policy == CursorPolicy::Rotate)
                || selection_rotates);
        let direction = if rotate {
            self.rotate_cursor_direction(cx).unwrap_or(0)
        } else {
            0
        };
        let tool_index = (!rotate)
            .then(|| crate::app::cursor::tool_cursor_index(effective_tool, policy))
            .flatten();
        // Activate the target mode before clearing others to avoid flashing IDC_ARROW.
        if rotate {
            crate::app::cursor::set_rotate(true, direction);
            crate::app::cursor::set_tool_cursor(None);
            self.refresh_brush_ring(cx);
        } else if tool_index.is_some() {
            crate::app::cursor::set_tool_cursor(tool_index);
            if rotate_tool {
                crate::app::cursor::set_rotate(false, 0);
            }
            self.refresh_brush_ring(cx);
        } else {
            self.refresh_brush_ring(cx);
            crate::app::cursor::set_tool_cursor(None);
            if rotate_tool {
                crate::app::cursor::set_rotate(false, 0);
            }
        }
        if crate::app::cursor::needs_painted_bitmap_cursor(tool_index) {
            cx.notify();
        }
        if rotate_tool
            && (policy != self.last_cursor
                || (rotate && !crate::app::cursor::native_rotate_available()))
        {
            self.last_cursor = policy;
            cx.notify();
        }
        self.sync_photrez_system_pointer(cx, effective_tool, policy);
    }

    /// Shift/Alt changed without a move: refresh the hover gate and live previews.
    pub(crate) fn canvas_modifiers_changed(
        &mut self,
        modifiers: gpui_kit::Modifiers,
        cx: &mut Context<Self>,
    ) {
        let modify = modifiers.shift
            || crate::input_policy::secondary(&modifiers, cfg!(target_os = "macos"));
        let modify_changed = self.pointer_modify != modify;
        let alt_changed = self.pointer_alt != modifiers.alt;
        let shape_changed = self
            .pending_gesture
            .as_mut()
            .filter(|pending| matches!(pending.tool, ToolId::Shape | ToolId::Selection))
            .is_some_and(|pending| {
                let changed = pending.shift != modifiers.shift || pending.alt != modifiers.alt;
                pending.shift = modifiers.shift;
                pending.alt = modifiers.alt;
                changed
            });
        let gradient_badge = self
            .pending_gesture
            .as_mut()
            .filter(|pending| pending.tool == ToolId::Gradient)
            .and_then(|pending| {
                let changed = pending.shift != modifiers.shift;
                pending.shift = modifiers.shift;
                changed.then(|| {
                    gradient_badge_for(
                        pending.start,
                        pending.last,
                        pending.shift,
                        pending.last_screen,
                    )
                })
            });
        self.pointer_modify = modify;
        self.pointer_alt = modifiers.alt;
        let gradient_changed = gradient_badge.is_some();
        if let Some(badge) = gradient_badge {
            self.state
                .update(cx, |state, _| state.gradient_badge = Some(badge));
        }
        if shape_changed || gradient_changed || modify_changed {
            cx.notify();
        }
        if alt_changed {
            self.sync_hover_cursor(cx);
            if cfg!(any(target_os = "linux", target_os = "freebsd")) {
                cx.set_pointer_hidden(self.system_pointer_hidden_for_gpui());
            }
            cx.notify();
        }
    }

    #[cfg(test)]
    pub(crate) fn pointer_modify_for_test(&self) -> bool {
        self.pointer_modify
    }

    /// The 22.5-degree bucket of the pointer around the layer centre.
    pub(crate) fn rotate_cursor_direction(&self, cx: &Context<Self>) -> Option<u8> {
        let position = self.hover_pos?;
        let (doc_w, doc_h) = self.active_document.as_ref()?.canvas.dimensions();
        let (x, y) = canvas_doc_coords_free(
            position,
            &self.canvas_bounds,
            (doc_w, doc_h),
            self.active_camera(),
        )?;
        if self.state.read(cx).active_tool == ToolId::Crop {
            let rect = self.state.read(cx).crop.rect?;
            let center = (rect[0] + rect[2] / 2.0, rect[1] + rect[3] / 2.0);
            return Some(crate::app::cursor::direction_bucket(center, (x, y)));
        }
        if self.state.read(cx).active_tool == ToolId::Selection {
            let selection = self.committed_selection()?;
            let center = (
                selection.x + selection.width / 2.0,
                selection.y + selection.height / 2.0,
            );
            return Some(crate::app::cursor::direction_bucket(center, (x, y)));
        }
        let (_, layer) = self.selected_layer_for_cursor(cx).ok()?;
        let (frame_w, frame_h) = crate::app::transform_geometry::layer_frame_size(&layer);
        let center =
            crate::app::transform_geometry::layer_center(&layer.transform, frame_w, frame_h);
        Some(crate::app::cursor::direction_bucket(
            (center.x, center.y),
            (x, y),
        ))
    }

    /// Whether a canvas drag owns the pointer and still needs the hover anchor.
    pub(crate) fn canvas_drag_active(&self) -> bool {
        self.transform_drag.is_some()
            || self.group_transform_drag.is_some()
            || self.pending_gesture.is_some()
            || self.selection_rotation_drag.is_some()
            || self.selection_resize_drag.is_some()
            || self.selection_move_drag.is_some()
            || self.move_marquee.is_some()
            || self.crop_drag.is_some()
            || self.brush_adjust.is_some()
            || self.text_edit_drag_anchor.is_some()
            || self.picker_canvas_sampling
            || self.pan.is_some()
    }

    /// The pointer left the canvas: no hover cursor or sprite may outlive it.
    pub(crate) fn canvas_hover_end(&mut self, cx: &mut Context<Self>) {
        let tool = if self.state.read(cx).color_picker.is_some() {
            ToolId::Eyedropper
        } else {
            self.state.read(cx).active_tool
        };
        let hover_policy = self.canvas_cursor_policy(cx);
        let had_painted_sprite = crate::app::cursor::needs_painted_bitmap_cursor(
            crate::app::cursor::tool_cursor_index(tool, hover_policy),
        ) || ((matches!(
            tool,
            ToolId::Crop | ToolId::Move | ToolId::Shape | ToolId::Selection
        ) && hover_policy == CursorPolicy::Rotate
            || (tool == ToolId::Selection && self.selection_rotation_drag.is_some()))
            && !crate::app::cursor::native_rotate_available());
        let erase_brush_ring = self.hover_pos.is_some()
            && matches!(
                self.state.read(cx).active_tool,
                ToolId::Brush | ToolId::Eraser
            );
        self.hover_pos = None;
        crate::app::cursor::set_rotate(false, 0);
        crate::app::cursor::set_brush_hidden(false);
        crate::app::cursor::set_tool_cursor(None);
        crate::app::ring_overlay::hide();
        self.native_ring_active = false;
        let policy_changed = self.last_cursor != CursorPolicy::SystemDefault;
        if policy_changed {
            self.last_cursor = CursorPolicy::SystemDefault;
        }
        if erase_brush_ring || policy_changed || had_painted_sprite {
            cx.notify();
        }
        self.release_photrez_system_pointer();
    }

    /// Re-evaluate native hover cursors after a key or tool change without a move.
    pub(crate) fn sync_hover_cursor(&mut self, cx: &mut Context<Self>) {
        crate::app::ring_overlay::hide();
        self.native_ring_active = false;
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
        let policy = self.canvas_cursor_policy(cx);
        let rotate = (matches!(tool, ToolId::Crop | ToolId::Move | ToolId::Shape)
            && policy == CursorPolicy::Rotate)
            || (tool == ToolId::Selection
                && (policy == CursorPolicy::Rotate || self.selection_rotation_drag.is_some()));
        let direction = if rotate {
            self.rotate_cursor_direction(cx).unwrap_or(0)
        } else {
            0
        };
        let tool_cursor = if self.hover_pos.is_some() && !rotate {
            crate::app::cursor::tool_cursor_index(tool, policy)
        } else {
            None
        };
        let brush_hidden =
            self.brush_cursor_shape(cx).is_some() && policy == CursorPolicy::SystemDefault;
        // Activate the next cursor mode before clearing inactive ones to prevent arrow flashes.
        if rotate {
            crate::app::cursor::set_rotate(true, direction);
            crate::app::cursor::set_tool_cursor(None);
            crate::app::cursor::set_brush_hidden(false);
        } else if tool_cursor.is_some() {
            crate::app::cursor::set_tool_cursor(tool_cursor);
            crate::app::cursor::set_rotate(false, 0);
            crate::app::cursor::set_brush_hidden(false);
        } else if brush_hidden {
            crate::app::cursor::set_brush_hidden(true);
            crate::app::cursor::set_rotate(false, 0);
            crate::app::cursor::set_tool_cursor(None);
        } else {
            crate::app::cursor::set_rotate(false, 0);
            crate::app::cursor::set_tool_cursor(None);
            crate::app::cursor::set_brush_hidden(false);
        }
        if self.hover_pos.is_some()
            && (crate::app::cursor::needs_painted_bitmap_cursor(tool_cursor)
                || (rotate && !crate::app::cursor::native_rotate_available()))
        {
            cx.notify();
        }
        self.sync_photrez_system_pointer(cx, tool, policy);
    }

    fn photrez_owns_pointer(&self, cx: &Context<Self>, tool: ToolId, policy: CursorPolicy) -> bool {
        if self.space_pressed || self.pan.is_some() || self.state.read(cx).overlay_owns_canvas() {
            return false;
        }
        if policy == CursorPolicy::NotAllowed {
            return false;
        }
        if matches!(tool, ToolId::Brush | ToolId::Eraser)
            && self.brush_cursor_shape(cx).is_some()
            && policy == CursorPolicy::SystemDefault
        {
            return !cfg!(windows);
        }
        if ((matches!(
            tool,
            ToolId::Crop | ToolId::Move | ToolId::Shape | ToolId::Selection
        ) && policy == CursorPolicy::Rotate)
            || (tool == ToolId::Selection && self.selection_rotation_drag.is_some()))
            && !crate::app::cursor::native_rotate_available()
        {
            return true;
        }
        if self.hover_pos.is_some()
            && crate::app::cursor::needs_painted_bitmap_cursor(
                crate::app::cursor::tool_cursor_index(tool, policy),
            )
        {
            return true;
        }
        false
    }

    fn sync_photrez_system_pointer(
        &mut self,
        cx: &Context<Self>,
        tool: ToolId,
        policy: CursorPolicy,
    ) {
        let hide = self.photrez_owns_pointer(cx, tool, policy);
        if self.system_pointer_hidden == hide {
            return;
        }
        self.system_pointer_hidden = hide;
        crate::app::cursor::set_photrez_pointer_active(hide);
        let _ = cx;
    }

    pub(crate) fn system_pointer_hidden_for_gpui(&self) -> bool {
        self.system_pointer_hidden
    }

    pub(crate) fn release_photrez_system_pointer(&mut self) {
        if !self.system_pointer_hidden {
            return;
        }
        self.system_pointer_hidden = false;
        crate::app::cursor::set_photrez_pointer_active(false);
    }
    pub(crate) fn close_context_menu(&mut self, cx: &mut Context<Self>) {
        self.state.update(cx, |state, _| state.context_menu = None);
        cx.notify();
    }

    pub(crate) fn canvas_pointer_up(
        &mut self,
        event: &MouseUpEvent,
        bounds: &Rc<Cell<Option<Bounds<Pixels>>>>,
        doc_size: (u32, u32),
        cx: &mut Context<Self>,
    ) {
        self.stop_edge_scroll();
        if self.text_edit_drag_anchor.is_some() {
            self.text_edit_pointer_up();
            return;
        }
        if self.selection_resize_drag.is_some() {
            let camera = self.active_camera();
            if let Some((x, y)) = canvas_doc_coords_free(event.position, bounds, doc_size, camera) {
                self.selection_resize_update((x, y), cx);
            }
            self.selection_resize_finish(cx);
            return;
        }
        if self.selection_rotation_drag.is_some() {
            // Apply the release coordinate before the commit, like the transform drag.
            let camera = self.active_camera();
            if let Some((x, y)) = canvas_doc_coords_free(event.position, bounds, doc_size, camera) {
                self.selection_rotate_update((x, y), event.modifiers.shift, cx);
            }
            self.selection_rotate_finish(cx);
            return;
        }
        if self.picker_canvas_sampling {
            self.picker_canvas_sampling = false;
            return;
        }
        if self.alt_sampling {
            self.alt_sampling = false;
            return;
        }
        if self.brush_adjust.take().is_some() {
            self.state.update(cx, |state, _| state.hud = None);
            cx.notify();
            return;
        }
        if self.transform_drag.is_some() || self.group_transform_drag.is_some() {
            let camera = self.active_camera();
            if let Some((x, y)) = canvas_doc_coords_free(event.position, bounds, doc_size, camera) {
                let modifiers = event.modifiers;
                self.update_transform_drag_immediately(
                    TransformDragUpdate {
                        point: (x, y),
                        screen: (f32::from(event.position.x), f32::from(event.position.y)),
                        shift: modifiers.shift,
                        alt: modifiers.alt,
                        bypass_snap: modifiers.control || modifiers.alt,
                    },
                    cx,
                );
            } else {
                self.flush_pending_transform_drag_update(cx);
            }
        }
        if self.finish_transform_drag(cx) {
            return;
        }
        if self.selection_move_drag.is_some() {
            let camera = self.active_camera();
            if let Some(point) = canvas_doc_coords_free(event.position, bounds, doc_size, camera) {
                self.selection_move_update(point, cx);
            }
            self.selection_move_finish(cx);
            return;
        }
        if self.move_marquee.is_some() {
            self.finish_move_marquee(cx);
            return;
        }
        if let Some(drag) = self.crop_drag.take() {
            self.snap_guides.clear();
            let changed = crate::app::crop::crop_snapshot(self.state.read(cx))
                .is_some_and(|snapshot| snapshot != drag.start_snapshot);
            if changed {
                self.state.update(cx, |state, _| {
                    state.crop.history.push(drag.start_snapshot);
                    state.crop.redo.clear();
                });
            }
            cx.notify();
            return;
        }
        #[cfg(feature = "input-measurement")]
        let accepted_up_at = self.input.has_active_brush().then(std::time::Instant::now);
        if self.end_pan(cx) {
            return;
        }
        let camera = self.active_camera();
        let mapped = self.pointer_doc_coords(event.position, bounds, doc_size);
        let inside_surface = bounds
            .get()
            .map(|surface| surface.contains(&event.position))
            .unwrap_or(false);
        if let Some(pending) = self.pending_gesture.as_mut() {
            if pending.crop_modern_create {
                pending.shift = event.modifiers.shift;
                if pending.crop_modern_drag_started
                    && let (Some(start), Some(end)) = (
                        canvas_doc_coords_free(
                            crop_pointer_screen_point(pending.start_screen),
                            bounds,
                            doc_size,
                            camera,
                        ),
                        canvas_doc_coords_free(
                            crop_pointer_screen_point(pending.last_screen),
                            bounds,
                            doc_size,
                            camera,
                        ),
                    )
                {
                    pending.start = start;
                    pending.last = end;
                }
            } else {
                pending.last_screen = (f64::from(event.position.x), f64::from(event.position.y));
                if matches!(pending.tool, ToolId::Shape | ToolId::Selection) {
                    pending.shift = event.modifiers.shift;
                    pending.alt = event.modifiers.alt;
                }
                if pending.tool == ToolId::Gradient {
                    pending.shift = event.modifiers.shift;
                }
                if let Some((x, y)) = mapped {
                    pending.last = (x, y);
                }
            }
        }
        if let Some((x, y)) = mapped
            && self.input.has_active_brush()
        {
            let (x, y) = self.brush_axis_point(
                event.modifiers.shift,
                Some((f32::from(event.position.x), f32::from(event.position.y))),
                x,
                y,
            );
            let (smooth_x, smooth_y) = self.paint_smoother.add(x, y);
            let local = self.brush_local_point(smooth_x, smooth_y);
            if let Some((local_x, local_y)) = local {
                let produced = self.input.update_brush(local_x, local_y);
                if produced > 0 {
                    self.stamp_active_brush(produced);
                }
                let terminal = self.input.force_terminal_dab(local_x, local_y);
                if terminal > 0 {
                    self.stamp_active_brush(terminal);
                }
            }
        }
        if let Some(pending) = self.pending_gesture.take() {
            let _ = inside_surface;
            self.finish_pointer_gesture(pending, cx);
            return;
        }
        if self.input.has_active_brush() {
            #[cfg(feature = "input-measurement")]
            if let Some(at) = accepted_up_at {
                self.measurement.accepted_up(at);
            }
            self.commit_brush(cx);
        }
    }
}
