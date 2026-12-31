//! The canvas overlay: what the shell draws on top of the document, plus the
//! accessors that let a test read the cursor and frame it chose.

use super::*;

use crate::display::canvas_bridge::{BrushCursor, BrushRing};

impl App {
    /// The selection and crop chrome painted over the page this frame.
    ///
    /// The committed selection is document state; the drag preview is UI
    /// state. A live drag wins so the marquee follows the pointer before the
    /// core command commits.
    pub(super) fn canvas_overlay(&self, cx: &Context<Self>) -> CanvasOverlay {
        use photrez_core::document::content::SelectionShape as CoreSelectionShape;
        let mut overlay = CanvasOverlay::default();
        let mut selection_inverted = false;
        if let Some(doc_id) = self.active_document.as_ref().map(|doc| doc.doc_id.clone())
            && let Some(selection) = self
                .sessions
                .get(&doc_id)
                .map(|session| session.loaded_document().content_snapshot())
                .and_then(|content| content.selection)
        {
            let inverted = selection.inverted.unwrap_or(false);
            overlay.selection = Some(crate::display::canvas_bridge::SelectionOverlay {
                x: selection.x,
                y: selection.y,
                w: selection.width,
                h: selection.height,
                ellipse: matches!(selection.shape, Some(CoreSelectionShape::Ellipse)),
                angle: selection.angle,
                inverted,
                edit_mode: false,
            });
            selection_inverted = inverted;
        }
        let state = self.state.read(cx);
        if let Some(drag) = state.selection_drag {
            overlay.selection = Some(crate::display::canvas_bridge::SelectionOverlay {
                x: drag.rect[0],
                y: drag.rect[1],
                w: drag.rect[2],
                h: drag.rect[3],
                ellipse: drag.ellipse,
                angle: drag.angle,
                inverted: false,
                edit_mode: false,
            });
        }
        if let Some(rotation) = self.selection_rotation_drag.as_ref()
            && let Some(selection) = overlay.selection.as_mut()
        {
            selection.angle = rotation.preview_angle;
        }
        if let Some(resize) = self.selection_resize_drag.as_ref()
            && let Some(selection) = overlay.selection.as_mut()
        {
            selection.x = resize.preview.x;
            selection.y = resize.preview.y;
            selection.w = resize.preview.width;
            selection.h = resize.preview.height;
        }
        if let Some(selection) = overlay.selection.as_mut() {
            selection.edit_mode = self.selection_edit_mode
                && state.active_tool == crate::state::ToolId::Selection
                && state.selection_drag.is_none()
                && !selection_inverted;
        }
        // The rotate sprite follows the pointer angle about
        // the selection centre while a pin drag rotates, and on the pin hover
        // in edit mode.
        if state.active_tool == crate::state::ToolId::Selection
            && !self.custom_cursors_registered()
            && !state.overlay_owns_canvas()
            && state.color_picker.is_none()
        {
            let mut sprite_point = None;
            if self.selection_rotation_drag.is_some() {
                sprite_point = self.hover_pos;
            } else if overlay
                .selection
                .as_ref()
                .is_some_and(|selection| selection.edit_mode)
                && let (Some(position), Some(doc_size)) = (
                    self.hover_pos,
                    self.active_document
                        .as_ref()
                        .map(|document| document.canvas.dimensions()),
                )
                && let Some(selection) = overlay.selection.as_ref()
            {
                let zoom = self
                    .effective_camera()
                    .map(|camera| camera.zoom as f64)
                    .unwrap_or(1.0);
                let (top_mid, normal) = crate::app::transform_geometry::selection_pin(
                    selection.x,
                    selection.y,
                    selection.w,
                    selection.h,
                    selection.angle,
                );
                let pin = (
                    top_mid.x + normal.x * 24.0 / zoom,
                    top_mid.y + normal.y * 24.0 / zoom,
                );
                if let Some((x, y)) = crate::app::canvas_input::canvas_doc_coords_free(
                    position,
                    &self.canvas_bounds,
                    doc_size,
                    self.active_camera(),
                ) {
                    let distance = ((x - pin.0).powi(2) + (y - pin.1).powi(2)).sqrt() * zoom;
                    if distance < 12.0 {
                        sprite_point = Some(position);
                    }
                }
            }
            if let (Some(position), Some(selection)) = (sprite_point, overlay.selection.as_ref())
                && let Some(doc_size) = self
                    .active_document
                    .as_ref()
                    .map(|document| document.canvas.dimensions())
                && let Some((x, y)) = crate::app::canvas_input::canvas_doc_coords_free(
                    position,
                    &self.canvas_bounds,
                    doc_size,
                    self.active_camera(),
                )
            {
                let centre = crate::app::transform_geometry::Point {
                    x: selection.x + selection.w / 2.0,
                    y: selection.y + selection.h / 2.0,
                };
                let angle = crate::app::transform_geometry::angle_about(
                    centre,
                    crate::app::transform_geometry::Point { x, y },
                ) + 45.0;
                overlay.rotate_cursor = Some(crate::display::canvas_bridge::RotateCursorOverlay {
                    position: [f32::from(position.x), f32::from(position.y)],
                    angle: angle as f32,
                });
            }
        }
        // The Move tool paints the same rotate sprite on a rotate hover, so
        // the pointer reads as a rotation rather than a crosshair. Windows
        // uses the native cursor instead, so the sprite would double it.
        if matches!(
            state.active_tool,
            crate::state::ToolId::Move | crate::state::ToolId::Shape
        ) && state.show_transform_controls
            && self.pan.is_none()
            && !self.space_pressed
            && !self.custom_cursors_registered()
            && !state.overlay_owns_canvas()
            && state.color_picker.is_none()
            && let (Some(position), Some(doc_size)) = (
                self.hover_pos,
                self.active_document
                    .as_ref()
                    .map(|document| document.canvas.dimensions()),
            )
            && let Ok((_, layer)) = self.selected_layer_for_cursor(cx)
            && (state.active_tool == crate::state::ToolId::Move
                || matches!(
                    layer.layer_type,
                    photrez_core::document::content::LayerType::Shape
                ))
            && crate::app::transform_geometry::layer_can_transform(&layer)
        {
            let zoom = self
                .effective_camera()
                .map(|camera| camera.zoom as f64)
                .unwrap_or(1.0);
            let (frame_w, frame_h) = crate::app::transform_geometry::layer_frame_size(&layer);
            if let Some((x, y)) = crate::app::canvas_input::canvas_doc_coords_free(
                position,
                &self.canvas_bounds,
                doc_size,
                self.active_camera(),
            ) {
                let hover = crate::app::transform_geometry::detect_handle(
                    crate::app::transform_geometry::Point { x, y },
                    &layer.transform,
                    frame_w,
                    frame_h,
                    zoom,
                );
                if hover == Some(crate::app::transform_geometry::Handle::Rotate) {
                    let centre = crate::app::transform_geometry::layer_center(
                        &layer.transform,
                        frame_w,
                        frame_h,
                    );
                    let angle = crate::app::transform_geometry::angle_about(
                        centre,
                        crate::app::transform_geometry::Point { x, y },
                    ) + 45.0;
                    overlay.rotate_cursor =
                        Some(crate::display::canvas_bridge::RotateCursorOverlay {
                            position: [f32::from(position.x), f32::from(position.y)],
                            angle: angle as f32,
                        });
                }
            }
        }
        if state.active_tool == crate::state::ToolId::Crop
            && state.crop.rect.is_some()
            && self.canvas_cursor_policy(cx) == crate::input_policy::CursorPolicy::Rotate
            && self.pan.is_none()
            && !self.space_pressed
            && !self.custom_cursors_registered()
            && !state.overlay_owns_canvas()
            && state.color_picker.is_none()
            && let (Some(position), Some(doc_size), Some(rect)) = (
                self.hover_pos,
                self.active_document
                    .as_ref()
                    .map(|document| document.canvas.dimensions()),
                state.crop.rect,
            )
            && let Some((x, y)) = crate::app::canvas_input::canvas_doc_coords_free(
                position,
                &self.canvas_bounds,
                doc_size,
                self.active_camera(),
            )
        {
            let center = crate::app::transform_geometry::Point {
                x: rect[0] + rect[2] / 2.0,
                y: rect[1] + rect[3] / 2.0,
            };
            let angle = crate::app::transform_geometry::angle_about(
                center,
                crate::app::transform_geometry::Point { x, y },
            ) + 45.0;
            overlay.rotate_cursor = Some(crate::display::canvas_bridge::RotateCursorOverlay {
                position: [f32::from(position.x), f32::from(position.y)],
                angle: angle as f32,
            });
        }
        let modern_crop_creation = self.pending_gesture.as_ref().filter(|gesture| {
            gesture.tool == crate::state::ToolId::Crop
                && gesture.crop_modern_create
                && gesture.crop_modern_drag_started
        });
        if let (Some([x, y, width, height]), Some(bounds), Some(doc_size)) = (
            modern_crop_creation.and_then(|gesture| gesture.crop_modern_preview),
            self.canvas_bounds.get(),
            self.active_document
                .as_ref()
                .map(|document| document.canvas.dimensions()),
        ) && let Some((page_x, page_y, page_w, page_h)) =
            crate::display::canvas_bridge::camera_placement(
                f32::from(bounds.size.width),
                f32::from(bounds.size.height),
                doc_size.0 as f32,
                doc_size.1 as f32,
                self.active_camera(),
            )
        {
            let origin_x = f64::from(f32::from(bounds.origin.x) + page_x);
            let origin_y = f64::from(f32::from(bounds.origin.y) + page_y);
            overlay.crop_create_preview = Some((
                origin_x + x * f64::from(page_w) / f64::from(doc_size.0),
                origin_y + y * f64::from(page_h) / f64::from(doc_size.1),
                width * f64::from(page_w) / f64::from(doc_size.0),
                height * f64::from(page_h) / f64::from(doc_size.1),
            ));
        }
        if modern_crop_creation.is_none()
            && let Some(crop) = state.crop.rect
        {
            overlay.crop = Some((crop[0], crop[1], crop[2], crop[3]));
        }
        overlay.crop_rotation =
            if state.crop.interaction == crate::crop_geometry::CropInteraction::Classic {
                state.crop.rotation
            } else {
                0.0
            };
        overlay.crop_delete_pixels = state.crop.delete_pixels;
        overlay.crop_guides = state.crop.guides;
        overlay.crop_preview_active = self.crop_preview_active_for_overlay(cx);
        overlay.crop_transform_active = self.crop_transform_active(cx);
        overlay.guides = self.snap_guides.clone();
        if let Some(pending) = self
            .pending_gesture
            .as_ref()
            .filter(|gesture| gesture.tool == crate::state::ToolId::Gradient)
        {
            let end = if pending.shift {
                crate::app::canvas_input::snap_angle_45(pending.start, pending.last)
            } else {
                pending.last
            };
            overlay.gradient_line = Some(GradientLine {
                start: [pending.start.0, pending.start.1],
                end: [end.0, end.1],
                radial: state.gradient_radial,
            });
        }
        overlay.shape_preview = self.shape_preview_cache.as_ref().map(|(key, image)| {
            // Place the padded raster at its own size, not the gesture rect; the
            // bitmap may be display-scaled, so map it back to document units.
            let size = image.size(0);
            let scale = key.scale.max(f64::MIN_POSITIVE);
            crate::display::canvas_bridge::ShapePreview {
                rect: (
                    key.rect.0,
                    key.rect.1,
                    f64::from(size.width.0) / scale,
                    f64::from(size.height.0) / scale,
                ),
                image: image.clone(),
            }
        });
        if let Some(pending) = self
            .pending_gesture
            .as_ref()
            .filter(|gesture| gesture.tool == crate::state::ToolId::Text)
        {
            let dx = pending.last_screen.0 - pending.start_screen.0;
            let dy = pending.last_screen.1 - pending.start_screen.1;
            if (dx * dx + dy * dy).sqrt() > 3.0 {
                overlay.text_box_preview = Some(crate::app::canvas_input::normalized_rect(
                    pending.start,
                    pending.last,
                ));
            }
        }
        overlay.move_marquee = self
            .move_marquee
            .as_ref()
            .and_then(|marquee| marquee.rect());
        overlay.cross_doc_drop_preview = self.cross_doc_drop_preview_rect();
        // A cleared selection keeps row 0 as the native primary; it must not
        // paint a transform frame for a layer the user no longer selected.
        // The canvas viewport paints the frame for the Shape tool too, so
        // a shape drawn and auto-selected keeps its handles until the tool
        // changes; the frame bounds come from `layer_frame_size`, which reads
        // the shape rectangle rather than the document-sized bitmap.
        if matches!(
            state.active_tool,
            crate::state::ToolId::Move | crate::state::ToolId::Shape
        ) && state.selected_layers.contains(&state.selected_layer)
        {
            if state.selected_layers.len() > 1 {
                if let Some(frame) = self.group_overlay_frame(cx) {
                    let drag = self.group_transform_drag.as_ref();
                    overlay.transform = gesture_transform_frame(
                        frame,
                        drag.map(|drag| drag.mode),
                        drag.is_some_and(|drag| drag.rotated_from_pin),
                    );
                    overlay.transform_controls = state.show_transform_controls;
                }
            } else if let Ok((_, layer)) = self.selected_layer_for_cursor(cx) {
                // A single selected layer under Move keeps its frame at
                // rest, like the 0.1 build's editor: the bounding box and its
                // handles stay visible so the layer is always grabbable. A
                // fully locked layer is skipped: its handles would promise a
                // drag the transform refuses.
                let transformable = crate::app::transform_geometry::layer_can_transform(&layer);
                overlay.transform_controls = state.show_transform_controls && transformable;
                if transformable {
                    let active_drag = self
                        .transform_drag
                        .as_ref()
                        .filter(|drag| drag.layer_id == layer.id);
                    let transform = active_drag
                        .map(|drag| drag.preview.clone())
                        .unwrap_or_else(|| layer.transform.clone());
                    let (frame_w, frame_h) =
                        crate::app::transform_geometry::layer_frame_size(&layer);
                    let corners =
                        crate::app::transform_geometry::layer_corners(&transform, frame_w, frame_h);
                    let mid =
                        |a: crate::app::transform_geometry::Point,
                         b: crate::app::transform_geometry::Point| {
                            crate::app::transform_geometry::Point {
                                x: (a.x + b.x) / 2.0,
                                y: (a.y + b.y) / 2.0,
                            }
                        };
                    let handles = [
                        corners[0],
                        corners[1],
                        corners[2],
                        corners[3],
                        mid(corners[0], corners[1]),
                        mid(corners[1], corners[2]),
                        mid(corners[2], corners[3]),
                        mid(corners[3], corners[0]),
                    ];
                    overlay.transform = gesture_transform_frame(
                        TransformFrame {
                            corners: corners.map(|point| [point.x, point.y]),
                            handles: handles.map(|point| [point.x, point.y]),
                            handles_visible: [true; 8],
                            show_pin: true,
                        },
                        active_drag.map(|drag| drag.mode),
                        active_drag.is_some_and(|drag| drag.rotated_from_pin),
                    );
                }
            }
        }
        // A non-active layer under the Move pointer gets a 1 px accent outline.
        if state.active_tool == crate::state::ToolId::Move
            && state.move_auto_select
            && state.color_picker.is_none()
            && self.pending_gesture.is_none()
            && self.transform_drag.is_none()
            && self.move_marquee.is_none()
            && self.canvas_cross_doc_drag.is_none()
            && let (Some(position), Some(_)) = (self.hover_pos, self.canvas_bounds.get())
        {
            let doc_size = self
                .active_document
                .as_ref()
                .map(|document| document.canvas.dimensions());
            if let Some(doc_size) = doc_size
                && let Some((x, y)) = crate::app::canvas_input::canvas_doc_coords(
                    position,
                    &self.canvas_bounds,
                    doc_size,
                    self.active_camera(),
                )
                && (self.pointer_modify || !self.active_frame_handle_owns((x, y), cx))
                && let Some(core_id) = self.layer_hit_at(x, y)
            {
                let active_core = state
                    .layers
                    .iter()
                    .find(|row| row.id == state.selected_layer)
                    .and_then(|row| row.core_id.as_deref());
                if active_core != Some(core_id.as_str())
                    && let Some(doc_id) = self
                        .active_document
                        .as_ref()
                        .map(|document| document.doc_id.clone())
                {
                    overlay.hover_highlight =
                        self.sessions
                            .get(&doc_id)
                            .map(|session| session.loaded_document().content_snapshot())
                            .and_then(|content| {
                                content.layers.iter().find(|layer| layer.id == core_id).map(
                                    |layer| {
                                        let (frame_w, frame_h) =
                                            crate::app::transform_geometry::layer_frame_size(layer);
                                        crate::app::transform_geometry::layer_corners(
                                            &layer.transform,
                                            frame_w,
                                            frame_h,
                                        )
                                        .map(|corner| [corner.x, corner.y])
                                    },
                                )
                            });
                }
            }
        }
        if state.active_tool == crate::state::ToolId::Crop {
            overlay.selection = None;
        }
        if !crate::app::ring_overlay::visible() {
            overlay.brush_cursor = self.brush_cursor_shape(cx);
        }
        if !self.custom_cursors_registered() {
            let state = self.state.read(cx);
            let policy = self.canvas_cursor_policy(cx);
            let effective_tool = if state.color_picker.is_some()
                || (self.pointer_alt
                    && self.brush_adjust.is_none()
                    && matches!(
                        state.active_tool,
                        crate::state::ToolId::Brush | crate::state::ToolId::Eraser
                    )) {
                crate::state::ToolId::Eyedropper
            } else {
                state.active_tool
            };
            if self.hover_pos.is_some()
                && !state.overlay_owns_canvas()
                && self.pan.is_none()
                && !self.space_pressed
                && let (Some(tool_index), Some(position)) = (
                    crate::app::cursor::bitmap_tool_index(effective_tool, policy),
                    self.hover_pos,
                )
            {
                overlay.tool_cursor = Some(crate::display::canvas_bridge::ToolCursorOverlay {
                    position: [f32::from(position.x), f32::from(position.y)],
                    index: tool_index,
                });
            }
        }
        overlay
    }

    fn active_canvas_dimensions(&self) -> Option<(u32, u32)> {
        self.active_document
            .as_ref()
            .map(|document| document.canvas.dimensions())
    }

    /// The display scale a Shape drag preview rasterizes at, never above 1:1.
    fn shape_preview_scale(&self) -> f64 {
        let Some((doc_w, doc_h)) = self.active_canvas_dimensions() else {
            return 1.0;
        };
        let scale = crate::app::canvas_input::display_scale_unclamped(
            &self.canvas_bounds,
            (doc_w, doc_h),
            self.active_camera(),
        );
        scale.clamp(0.05, 1.0)
    }

    /// The brush ring in document space, or `None` when no ring may show.
    pub(crate) fn brush_cursor_shape(&self, cx: &Context<Self>) -> Option<BrushCursor> {
        if self.pan.is_some()
            || self.space_pressed
            || (self.pointer_alt && self.brush_adjust.is_none())
            || self.canvas_cursor_policy(cx) == crate::input_policy::CursorPolicy::NotAllowed
        {
            return None;
        }
        let (is_eraser, size, hardness) = {
            let state = self.state.read(cx);
            if state.overlay_owns_canvas() || state.color_picker.is_some() {
                return None;
            }
            match state.active_tool {
                crate::state::ToolId::Eraser => (true, state.eraser.size, state.eraser.hardness),
                crate::state::ToolId::Brush => (false, state.brush.size, state.brush.hardness),
                _ => return None,
            }
        };
        let position = self.hover_pos?;
        let over_menu = {
            let state = self.state.read(cx);
            state.brush_menu.is_some()
                && state
                    .bounds
                    .brush_menu_panel
                    .get()
                    .is_some_and(|bounds| bounds.contains(&position))
        };
        if over_menu {
            return None;
        }
        let (doc_w, doc_h) = self.active_canvas_dimensions()?;
        let center = crate::app::canvas_input::canvas_doc_position(
            position,
            &self.canvas_bounds,
            (doc_w, doc_h),
            self.active_camera(),
        )?;
        let radius_scale =
            photrez_core::raster::brush::tip::get_brush_cursor_radius_scale(hardness);
        let base = (size / 2.0) * radius_scale;
        let (scale_x, scale_y, rotation) = self
            .selected_layer_for_cursor(cx)
            .map(|(_, layer)| {
                (
                    layer.transform.scale_x,
                    layer.transform.scale_y,
                    layer.transform.rotation.to_radians(),
                )
            })
            .unwrap_or((1.0, 1.0, 0.0));
        Some(BrushCursor {
            center: [center.0, center.1],
            radii: [base * scale_x.abs(), base * scale_y.abs()],
            rotation,
            crosshair: !is_eraser,
        })
    }

    /// The brush ring in window space for the native overlay and the painted
    /// fallback.
    pub(crate) fn brush_ring_for_overlay(&self, cx: &Context<Self>) -> Option<BrushRing> {
        let cursor = self.brush_cursor_shape(cx)?;
        let position = self.hover_pos?;
        let (doc_w, doc_h) = self.active_canvas_dimensions()?;
        let scale = crate::app::canvas_input::display_scale_unclamped(
            &self.canvas_bounds,
            (doc_w, doc_h),
            self.active_camera(),
        ) as f32;
        Some(BrushRing {
            center: [f32::from(position.x), f32::from(position.y)],
            radii: [
                cursor.radii[0] as f32 * scale,
                cursor.radii[1] as f32 * scale,
            ],
            rotation: cursor.rotation as f32,
            crosshair: cursor.crosshair,
        })
    }
    /// Rasterize the pending Shape drag once per rect/params/scale change; replaced images retire.
    pub(crate) fn refresh_shape_preview(&mut self, cx: &Context<Self>) {
        let Some(pending) = self
            .pending_gesture
            .as_ref()
            .filter(|gesture| gesture.tool == crate::state::ToolId::Shape)
        else {
            self.clear_shape_preview();
            return;
        };
        let kind = self.state.read(cx).shape_kind;
        let shape_box = crate::app::canvas_input::compute_shape_box(
            kind,
            pending.start,
            pending.last,
            pending.shift,
            pending.alt,
        );
        let rect = (
            shape_box.doc_x,
            shape_box.doc_y,
            shape_box.width,
            shape_box.height,
        );
        let params = self.shape_params_for_rect(rect, cx);
        let margin = photrez_core::render::shape_render_margin(&params);
        let key = crate::display::canvas_bridge::ShapePreviewKey {
            document_id: self
                .active_document
                .as_ref()
                .map(|document| document.doc_id.clone())
                .unwrap_or_default(),
            rect: (
                shape_box.doc_x - margin,
                shape_box.doc_y - margin,
                shape_box.width,
                shape_box.height,
            ),
            params,
            scale: self.shape_preview_scale(),
            flip_h: shape_box.flip_h,
            flip_v: shape_box.flip_v,
        };
        if self
            .shape_preview_cache
            .as_ref()
            .is_some_and(|(cached, _)| *cached == key)
        {
            return;
        }
        let image = photrez_core::render::rasterize_shape_preview_scaled(&key.params, key.scale)
            .and_then(|(width, height, mut rgba)| {
                if key.flip_h || key.flip_v {
                    flip_rgba_in_place(
                        &mut rgba,
                        width as usize,
                        height as usize,
                        key.flip_h,
                        key.flip_v,
                    );
                }
                crate::display::canvas_bridge::render_image_from_rgba(width, height, &rgba)
            });
        if let Some((_, replaced)) = self.shape_preview_cache.take() {
            self.retired_textures.push(replaced);
        }
        self.shape_preview_cache = image.map(|image| (key, image));
    }

    /// Drop the cached Shape drag preview and retire its texture.
    pub(crate) fn clear_shape_preview(&mut self) {
        if let Some((_, image)) = self.shape_preview_cache.take() {
            self.retired_textures.push(image);
        }
    }

    #[cfg(test)]
    pub(crate) fn hover_highlight_for_test(&self, cx: &Context<Self>) -> Option<[[f64; 2]; 4]> {
        self.canvas_overlay(cx).hover_highlight
    }
    #[cfg(test)]
    pub(crate) fn rotate_cursor_for_test(
        &self,
        cx: &Context<Self>,
    ) -> Option<crate::display::canvas_bridge::RotateCursorOverlay> {
        self.canvas_overlay(cx).rotate_cursor
    }
    #[cfg(test)]
    pub(crate) fn brush_cursor_for_test(&self, cx: &Context<Self>) -> Option<BrushCursor> {
        self.brush_cursor_shape(cx)
    }
    #[cfg(test)]
    pub(crate) fn gradient_line_for_test(&self, cx: &Context<Self>) -> Option<GradientLine> {
        self.canvas_overlay(cx).gradient_line
    }
    #[cfg(test)]
    pub(crate) fn transform_frame_for_test(&self, cx: &Context<Self>) -> Option<TransformFrame> {
        self.canvas_overlay(cx).transform
    }
    #[cfg(test)]
    pub(crate) fn shape_preview_for_test(
        &mut self,
        cx: &Context<Self>,
    ) -> Option<(f64, f64, f64, f64)> {
        self.refresh_shape_preview(cx);
        self.shape_preview_cache.as_ref().map(|(key, _)| key.rect)
    }
    #[cfg(test)]
    pub(crate) fn shape_preview_image_ptr_for_test(&mut self, cx: &Context<Self>) -> Option<usize> {
        self.refresh_shape_preview(cx);
        self.shape_preview_cache
            .as_ref()
            .map(|(_, image)| std::sync::Arc::as_ptr(image) as usize)
    }
    #[cfg(test)]
    pub(crate) fn shape_preview_paint_rect_for_test(
        &mut self,
        cx: &Context<Self>,
    ) -> Option<(f64, f64, f64, f64)> {
        self.refresh_shape_preview(cx);
        self.canvas_overlay(cx)
            .shape_preview
            .map(|preview| preview.rect)
    }
    #[cfg(test)]
    pub(crate) fn text_box_preview_for_test(
        &self,
        cx: &Context<Self>,
    ) -> Option<(f64, f64, f64, f64)> {
        self.canvas_overlay(cx).text_box_preview
    }
    #[cfg(test)]
    pub(crate) fn cross_doc_drop_preview_for_test(
        &self,
        cx: &Context<Self>,
    ) -> Option<(f64, f64, f64, f64)> {
        self.canvas_overlay(cx).cross_doc_drop_preview
    }
}

/// Active-gesture chrome: Move hides the frame, Resize keeps the outline with
/// only its handle, Rotate keeps the pin only when the gesture started on it.
fn gesture_transform_frame(
    frame: TransformFrame,
    mode: Option<crate::app::transform_move::TransformMode>,
    rotated_from_pin: bool,
) -> Option<TransformFrame> {
    use crate::app::transform_move::TransformMode;
    let Some(mode) = mode else {
        return Some(frame);
    };
    match mode {
        TransformMode::Move => None,
        TransformMode::Rotate => Some(TransformFrame {
            handles_visible: [false; 8],
            show_pin: rotated_from_pin,
            ..frame
        }),
        TransformMode::Resize(handle) => {
            let mut handles_visible = [false; 8];
            if let Some(index) = handle_index(handle) {
                handles_visible[index] = true;
            }
            Some(TransformFrame {
                handles_visible,
                show_pin: false,
                ..frame
            })
        }
    }
}

fn handle_index(handle: crate::app::transform_geometry::Handle) -> Option<usize> {
    use crate::app::transform_geometry::Handle;
    match handle {
        Handle::Nw => Some(0),
        Handle::Ne => Some(1),
        Handle::Se => Some(2),
        Handle::Sw => Some(3),
        Handle::N => Some(4),
        Handle::E => Some(5),
        Handle::S => Some(6),
        Handle::W => Some(7),
        Handle::Move | Handle::Rotate => None,
    }
}

fn flip_rgba_in_place(rgba: &mut [u8], width: usize, height: usize, flip_h: bool, flip_v: bool) {
    if width == 0 || height == 0 {
        return;
    }
    let row_bytes = width * 4;
    if flip_v {
        for top in 0..(height / 2) {
            let bottom = height - 1 - top;
            let (upper, lower) = rgba.split_at_mut(bottom * row_bytes);
            upper[top * row_bytes..(top + 1) * row_bytes].swap_with_slice(&mut lower[..row_bytes]);
        }
    }
    if flip_h {
        for row in rgba.chunks_exact_mut(row_bytes) {
            for left in 0..(width / 2) {
                let right = width - 1 - left;
                let a = left * 4;
                let b = right * 4;
                for c in 0..4 {
                    row.swap(a + c, b + c);
                }
            }
        }
    }
}
