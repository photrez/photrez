//! The canvas viewport: camera actions, wheel navigation and space/middle pan.
//!
//! The camera is a derived view of the active document, never document truth:
//! the page placement it produces is the same one the display seam paints and
//! the pointer mapping reads. Camera changes persist into the session's `.ptz`
//! viewport envelope, which is a session field and does not dirty the document.

use gpui_kit::{
    Context, KeyDownEvent, KeyUpEvent, MouseDownEvent, MouseMoveEvent, Pixels, Point, ScrollDelta,
    ScrollEvent,
};

use crate::display::canvas_bridge::Camera;

use super::App;

const FIT_PADDING: f32 = 80.;
const ZOOM_STEP: f32 = 1.25;
const WHEEL_LINE_PX: f32 = 20.;

/// The Navigator zoom row's slider range. The camera itself allows a wider
/// wheel range; the slider covers the useful editing band and the +/- buttons
/// stop at the same edges.
pub(crate) const NAV_ZOOM_MIN: f32 = 0.05;
pub(crate) const NAV_ZOOM_MAX: f32 = 4.0;

#[derive(Clone, PartialEq, Debug, Default, gpui_kit::Action)]
#[action(namespace = photrez, no_json)]
pub(crate) struct ZoomInAction;

#[derive(Clone, PartialEq, Debug, Default, gpui_kit::Action)]
#[action(namespace = photrez, no_json)]
pub(crate) struct ZoomOutAction;

#[derive(Clone, PartialEq, Debug, Default, gpui_kit::Action)]
#[action(namespace = photrez, no_json)]
pub(crate) struct FitToScreenAction;

#[derive(Clone, PartialEq, Debug, Default, gpui_kit::Action)]
#[action(namespace = photrez, no_json)]
pub(crate) struct ActualSizeAction;

#[derive(Clone, PartialEq, Debug, Default, gpui_kit::Action)]
#[action(namespace = photrez, no_json)]
pub(crate) struct ZoomToSelectionAction;

#[derive(Clone, Copy, Debug)]
pub(crate) struct PanDrag {
    start: Point<Pixels>,
    camera: Camera,
}

impl App {
    pub(crate) fn active_camera(&self) -> Option<Camera> {
        self.active_document
            .as_ref()
            .and_then(|document| document.camera)
    }

    pub(crate) fn viewport_size(&self) -> Option<(f32, f32)> {
        let bounds = self.canvas_bounds.get()?;
        Some((bounds.size.width.into(), bounds.size.height.into()))
    }

    fn document_size(&self) -> Option<(f32, f32)> {
        let canvas = self.active_document.as_ref()?.canvas.dimensions();
        Some((canvas.0 as f32, canvas.1 as f32))
    }

    /// The concrete camera the display currently uses: the saved camera when
    /// the user has taken over the view, otherwise the live fit.
    pub(crate) fn effective_camera(&self) -> Option<Camera> {
        if let Some(camera) = self.active_camera() {
            return Some(camera);
        }
        let (viewport_w, viewport_h) = self.viewport_size()?;
        let (doc_w, doc_h) = self.document_size()?;
        Camera::fit(viewport_w, viewport_h, doc_w, doc_h)
    }

    pub(crate) fn set_camera(&mut self, camera: Camera, cx: &mut Context<Self>) {
        let Some(document) = self.active_document.as_mut() else {
            return;
        };
        document.camera = Some(camera);
        self.persist_camera(camera);
        cx.notify();
    }

    fn persist_camera(&mut self, camera: Camera) {
        let Some(doc_id) = self
            .active_document
            .as_ref()
            .map(|document| document.doc_id.clone())
        else {
            return;
        };
        if let Some(session) = self.sessions.get_mut(&doc_id) {
            session.loaded_document_mut().set_viewport(
                camera.x as f64,
                camera.y as f64,
                camera.zoom as f64,
            );
        }
    }

    /// Fire a zoom action around the viewport centre, the anchor for
    /// zoom in and out.
    fn zoom_around_centre(&mut self, factor: f32, cx: &mut Context<Self>) {
        let Some((viewport_w, viewport_h)) = self.viewport_size() else {
            return;
        };
        // Retarget from an in-flight animation's target, so rapid presses land
        // on exact steps instead of stacking eased fractions.
        let mut camera = match self.zoom_anim.map(|anim| anim.target) {
            Some(target) => target,
            None => {
                let Some(camera) = self.effective_camera() else {
                    return;
                };
                camera
            }
        };
        camera.zoom_to_point(factor, viewport_w / 2., viewport_h / 2.);
        self.animate_zoom_to(camera, cx);
    }

    fn animate_zoom_to(&mut self, target: Camera, cx: &mut Context<Self>) {
        if cx.reduce_motion() || cfg!(test) {
            self.zoom_anim = None;
            self.set_camera(target, cx);
            return;
        }
        let from = self.effective_camera().unwrap_or(target);
        self.zoom_anim = Some(ZoomAnim {
            from,
            target,
            started: std::time::Instant::now(),
            viewport: self.viewport_size().unwrap_or_default(),
        });
        cx.notify();
    }

    /// Advance an in-flight zoom animation; true while another frame is due.
    pub(crate) fn step_zoom_animation(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(anim) = self.zoom_anim else {
            return false;
        };
        if self.viewport_size() != Some(anim.viewport) {
            self.zoom_anim = None;
            return false;
        }
        let (camera, done) = anim.sample(anim.started.elapsed().as_secs_f32());
        if done {
            self.zoom_anim = None;
        }
        self.set_camera(camera, cx);
        !done
    }

    /// Drop an in-flight zoom animation when another input takes the camera.
    pub(crate) fn cancel_zoom_animation(&mut self) {
        self.zoom_anim = None;
    }

    pub(crate) fn zoom_in(&mut self, cx: &mut Context<Self>) {
        self.zoom_around_centre(ZOOM_STEP, cx);
    }

    pub(crate) fn zoom_out(&mut self, cx: &mut Context<Self>) {
        self.zoom_around_centre(1. / ZOOM_STEP, cx);
    }

    pub(crate) fn fit_to_screen(&mut self, cx: &mut Context<Self>) {
        let (Some((viewport_w, viewport_h)), Some((doc_w, doc_h))) =
            (self.viewport_size(), self.document_size())
        else {
            return;
        };
        let fitted_camera = Camera::fit(viewport_w, viewport_h, doc_w, doc_h);
        if let Some(camera) = fitted_camera {
            self.animate_zoom_to(camera, cx);
        }
        let recentered = if let Some(camera) = fitted_camera {
            let doc_center_x =
                (f64::from(viewport_w) / 2.0 - f64::from(camera.x)) / f64::from(camera.zoom);
            let doc_center_y =
                (f64::from(viewport_h) / 2.0 - f64::from(camera.y)) / f64::from(camera.zoom);
            self.state.update(cx, |state, _| {
                if state.active_tool != crate::state::ToolId::Crop
                    || state.crop.interaction != crate::crop_geometry::CropInteraction::Modern
                {
                    return false;
                }
                let next_rect = state.crop.rect.map(|[_, _, w, h]| {
                    [
                        (doc_center_x - w / 2.0).round(),
                        (doc_center_y - h / 2.0).round(),
                        w,
                        h,
                    ]
                });
                if next_rect == state.crop.rect && state.crop.offset == (0.0, 0.0) {
                    return false;
                }
                crate::app::crop::push_crop_history(state);
                state.crop.rect = next_rect;
                state.crop.offset = (0.0, 0.0);
                true
            })
        } else {
            false
        };
        if recentered {
            cx.notify();
        }
    }

    /// Set the zoom outright, keeping the viewport's centre point anchored.
    /// The Navigator's track and +/- buttons drive this.
    pub(crate) fn set_zoom(&mut self, zoom: f32, cx: &mut Context<Self>) {
        self.cancel_zoom_animation();
        let Some(mut camera) = self.effective_camera() else {
            return;
        };
        let Some((viewport_w, viewport_h)) = self.viewport_size() else {
            return;
        };
        let target = zoom.clamp(NAV_ZOOM_MIN, NAV_ZOOM_MAX);
        let factor = target / camera.zoom;
        camera.zoom_to_point(factor, viewport_w / 2., viewport_h / 2.);
        self.set_camera(camera, cx);
    }

    /// Map a pointer x across the Navigator's laid-out zoom track onto the
    /// slider range and apply it. The fraction matches the shared slider
    /// visual, whose thumb centre rides `fraction * width`.
    pub(crate) fn set_zoom_from_x(&mut self, x: f32, cx: &mut Context<Self>) {
        let Some(bounds) = self.state.read(cx).bounds.nav_zoom_track.get() else {
            return;
        };
        let width = f32::from(bounds.size.width).max(1.);
        let fraction = ((x - f32::from(bounds.origin.x)) / width).clamp(0., 1.);
        let zoom = NAV_ZOOM_MIN + fraction * (NAV_ZOOM_MAX - NAV_ZOOM_MIN);
        self.set_zoom(zoom, cx);
    }

    pub(crate) fn actual_size(&mut self, cx: &mut Context<Self>) {
        let base = self
            .zoom_anim
            .map(|anim| anim.target)
            .or_else(|| self.effective_camera());
        let Some(mut camera) = base else {
            return;
        };
        let factor = 1. / camera.zoom;
        let Some((viewport_w, viewport_h)) = self.viewport_size() else {
            return;
        };
        camera.zoom_to_point(factor, viewport_w / 2., viewport_h / 2.);
        self.animate_zoom_to(camera, cx);
    }

    pub(crate) fn zoom_to_selection(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        self.cancel_zoom_animation();
        let (Some((viewport_w, viewport_h)), Some((doc_w, doc_h))) =
            (self.viewport_size(), self.document_size())
        else {
            return Err("the canvas has no viewport yet".to_string());
        };
        let selection = self
            .selection_bounds_for_viewport()
            .unwrap_or((0., 0., doc_w, doc_h));
        let left = selection.0.clamp(0., doc_w);
        let top = selection.1.clamp(0., doc_h);
        let right = (selection.0 + selection.2).clamp(0., doc_w);
        let bottom = (selection.1 + selection.3).clamp(0., doc_h);
        let width = (right - left).max(1.);
        let height = (bottom - top).max(1.);
        let zoom = ((viewport_w - FIT_PADDING) / width)
            .min((viewport_h - FIT_PADDING) / height)
            .clamp(0.05, 10.);
        let camera = Camera::new(
            (viewport_w - width * zoom) / 2. - left * zoom,
            (viewport_h - height * zoom) / 2. - top * zoom,
            zoom,
        )
        .ok_or_else(|| "the selection produces an invalid camera".to_string())?;
        self.set_camera(camera, cx);
        Ok(())
    }

    fn selection_bounds_for_viewport(&self) -> Option<(f32, f32, f32, f32)> {
        let doc_id = self.active_document.as_ref()?.doc_id.clone();
        let content = self
            .sessions
            .get(&doc_id)?
            .loaded_document()
            .content_snapshot();
        let selection = content.selection.as_ref()?;
        if selection.inverted == Some(true) {
            return None;
        }
        Some((
            selection.x as f32,
            selection.y as f32,
            selection.width as f32,
            selection.height as f32,
        ))
    }

    /// Centre the camera on the document point under a Navigator click.
    pub(crate) fn navigator_pan_to(
        &mut self,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) -> bool {
        self.navigator_pan(position, false, cx)
    }

    /// Keep centring during a Navigator drag, clamped to the document edge.
    pub(crate) fn navigator_drag_to(
        &mut self,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) -> bool {
        self.navigator_pan(position, true, cx)
    }

    fn navigator_pan(
        &mut self,
        position: Point<Pixels>,
        clamp_to_document: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        self.cancel_zoom_animation();
        let Some(nav) = self.navigator_bounds.get() else {
            return false;
        };
        let (Some((doc_w, doc_h)), Some((viewport_w, viewport_h))) =
            (self.document_size(), self.viewport_size())
        else {
            return false;
        };
        let Some(layout) = crate::display::canvas_bridge::navigator_layout(doc_w, doc_h) else {
            return false;
        };
        let local_x =
            f32::from(position.x) - crate::display::canvas_bridge::navigator_origin_x(nav);
        let local_y = f32::from(position.y)
            - f32::from(nav.origin.y)
            - crate::display::canvas_bridge::NAV_PAD;
        let x = (local_x - layout.offset_x) / layout.scale;
        let y = (local_y - layout.offset_y) / layout.scale;
        let (x, y) = if clamp_to_document {
            (x.clamp(0.0, doc_w), y.clamp(0.0, doc_h))
        } else {
            if x < 0. || y < 0. || x > doc_w || y > doc_h {
                return false;
            }
            (x, y)
        };
        let Some(mut camera) = self.effective_camera() else {
            return false;
        };
        camera.center_on(x, y, viewport_w, viewport_h);
        self.set_camera(camera, cx);
        true
    }

    pub(crate) fn zoom_in_action(&mut self, _: &ZoomInAction, cx: &mut Context<Self>) {
        self.zoom_in(cx);
    }

    pub(crate) fn zoom_out_action(&mut self, _: &ZoomOutAction, cx: &mut Context<Self>) {
        self.zoom_out(cx);
    }

    pub(crate) fn fit_to_screen_action(&mut self, _: &FitToScreenAction, cx: &mut Context<Self>) {
        self.fit_to_screen(cx);
    }

    pub(crate) fn actual_size_action(&mut self, _: &ActualSizeAction, cx: &mut Context<Self>) {
        self.actual_size(cx);
    }

    pub(crate) fn zoom_to_selection_action(
        &mut self,
        _: &ZoomToSelectionAction,
        cx: &mut Context<Self>,
    ) {
        let result = self.zoom_to_selection(cx);
        match result {
            Ok(()) => self.set_status_error(None, cx),
            Err(error) => self.show_action_error(format!("View: {error}"), cx),
        }
    }

    /// Wheel over the canvas: primary/Alt zooms, plain wheel pans, Shift pans sideways.
    pub(crate) fn canvas_scroll(&mut self, event: &ScrollEvent, cx: &mut Context<Self>) {
        // A modal dialog owns the input: the wheel behind it neither zooms
        // nor pans.
        if self.modal_input_active(cx) {
            return;
        }
        let Some(bounds) = self.canvas_bounds.get() else {
            return;
        };
        self.cancel_zoom_animation();
        let (delta_x, delta_y) = match event.delta {
            ScrollDelta::Pixels(delta) => (f32::from(delta.x), f32::from(delta.y)),
            ScrollDelta::Lines(delta) => (delta.x * WHEEL_LINE_PX, delta.y * WHEEL_LINE_PX),
            ScrollDelta::Pages(delta) => (
                delta.x * f32::from(bounds.size.width),
                delta.y * f32::from(bounds.size.height),
            ),
        };
        let Some(mut camera) = self.effective_camera() else {
            return;
        };
        if crate::input_policy::secondary(&event.modifiers, cfg!(target_os = "macos"))
            || event.modifiers.alt
        {
            // A wheel-up delta is positive on every backend, and wheel-up zooms in.
            if delta_y != 0. {
                let factor = if delta_y > 0. {
                    ZOOM_STEP
                } else {
                    1. / ZOOM_STEP
                };
                let local_x = f32::from(event.position.x) - f32::from(bounds.origin.x);
                let local_y = f32::from(event.position.y) - f32::from(bounds.origin.y);
                camera.zoom_to_point(factor, local_x, local_y);
            }
        } else if event.modifiers.shift {
            // Windows already moves a Shift+wheel delta onto x; read whichever axis came.
            let axis = if delta_y.abs() > delta_x.abs() {
                delta_y
            } else {
                delta_x
            };
            camera.pan(axis, 0.);
        } else {
            // The camera is the page's top-left: a wheel-up delta scrolls the page down.
            camera.pan(delta_x, delta_y);
        }
        self.set_camera(camera, cx);
    }

    pub(crate) fn canvas_space_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut gpui_kit::Window,
        cx: &mut Context<Self>,
    ) {
        // The font picker owns typed text and its navigation keys.
        if self.font_picker_key(event, cx) {
            return;
        }
        // An open menu owns navigation keys before the live text editor does.
        if self.state.read(cx).open_select.is_some() {
            match event.keystroke.key.as_str() {
                "down" => {
                    self.select_arrow(1, cx);
                    return;
                }
                "up" => {
                    self.select_arrow(-1, cx);
                    return;
                }
                "enter" => {
                    self.select_confirm(cx);
                    return;
                }
                "escape" => {
                    self.close_select(cx);
                    return;
                }
                _ => {}
            }
        }
        if self.state.read(cx).text_edit.is_some() && self.text_edit_key(event, cx) {
            return;
        }
        if self.state.read(cx).crop.edit.is_some() && self.crop_edit_key(event, cx) {
            return;
        }
        if event.keystroke.key == "space" && !event.is_held && !self.space_pressed {
            self.space_pressed = true;
            self.sync_hover_cursor(Some(window), cx);
            cx.notify();
        }
    }

    pub(crate) fn canvas_space_up(
        &mut self,
        event: &KeyUpEvent,
        window: &mut gpui_kit::Window,
        cx: &mut Context<Self>,
    ) {
        if event.keystroke.key == "space" && self.space_pressed {
            self.space_pressed = false;
            self.sync_hover_cursor(Some(window), cx);
            cx.notify();
        }
    }

    /// Window-level Space tracking, so panning does not depend on canvas focus.
    pub(crate) fn workspace_space_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut gpui_kit::Window,
        cx: &mut Context<Self>,
    ) {
        if event.keystroke.key != "space" || event.is_held || self.space_pressed {
            return;
        }
        if self.shortcut_input_blocked(cx) || self.state.read(cx).open_select.is_some() {
            return;
        }
        // The Layers panel binds Space to its own lock toggle.
        if let Some(focused) = window.focused(cx)
            && (focused == self.layers_tab_focus || focused == self.history_tab_focus)
        {
            return;
        }
        self.space_pressed = true;
        self.sync_hover_cursor(Some(window), cx);
        cx.notify();
    }

    pub(crate) fn workspace_space_up(
        &mut self,
        event: &KeyUpEvent,
        window: &mut gpui_kit::Window,
        cx: &mut Context<Self>,
    ) {
        if event.keystroke.key == "space" && self.space_pressed {
            self.space_pressed = false;
            self.sync_hover_cursor(Some(window), cx);
            cx.notify();
        }
    }

    /// Start a pan when Space is held or the middle button went down.
    pub(crate) fn begin_pan(
        &mut self,
        event: &MouseDownEvent,
        window: Option<&mut gpui_kit::Window>,
        cx: &mut Context<Self>,
    ) -> bool {
        let middle = event.button == gpui_kit::MouseButton::Middle;
        if !middle && !self.space_pressed {
            return false;
        }
        let Some(camera) = self.effective_camera() else {
            return false;
        };
        self.cancel_zoom_animation();
        self.pan = Some(PanDrag {
            start: event.position,
            camera,
        });
        self.sync_hover_cursor(window, cx);
        cx.notify();
        true
    }

    pub(crate) fn update_pan(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) -> bool {
        let Some(drag) = self.pan else {
            return false;
        };
        let mut camera = drag.camera;
        camera.pan(
            f32::from(event.position.x) - f32::from(drag.start.x),
            f32::from(event.position.y) - f32::from(drag.start.y),
        );
        self.set_camera(camera, cx);
        true
    }

    pub(crate) fn end_pan(
        &mut self,
        window: Option<&mut gpui_kit::Window>,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.pan.take().is_some() {
            self.sync_hover_cursor(window, cx);
            cx.notify();
            true
        } else {
            false
        }
    }

    /// Release latched navigation when the window loses input focus.
    pub(crate) fn release_navigation(
        &mut self,
        window: Option<&mut gpui_kit::Window>,
        cx: &mut Context<Self>,
    ) {
        self.stop_edge_scroll();
        let had_ring = self.hover_pos.is_some()
            && matches!(
                self.state.read(cx).active_tool,
                crate::state::ToolId::Brush | crate::state::ToolId::Eraser
            );
        self.hover_pos = None;
        crate::app::ring_overlay::hide();
        self.native_ring_active = false;
        if self.pan.take().is_some() || self.space_pressed {
            self.space_pressed = false;
            self.apply_canvas_cursor(window, cx);
            cx.notify();
        } else {
            self.apply_canvas_cursor(window, cx);
            if had_ring {
                cx.notify();
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn camera_for_test(&self) -> Option<Camera> {
        self.active_camera()
    }

    #[cfg(test)]
    pub(crate) fn session_viewport_for_test(&self) -> Option<(f64, f64, f64)> {
        let doc_id = self.active_document.as_ref()?.doc_id.clone();
        let viewport = &self
            .sessions
            .get(&doc_id)?
            .loaded_document()
            .session_meta()
            .viewport;
        Some((viewport.pan_x, viewport.pan_y, viewport.zoom))
    }
}

/// Duration of a discrete zoom animation.
pub(crate) const ZOOM_ANIM_SECONDS: f32 = 0.1;

/// One ease-out camera interpolation for a discrete zoom action.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ZoomAnim {
    pub(crate) from: Camera,
    pub(crate) target: Camera,
    pub(crate) started: std::time::Instant,
    pub(crate) viewport: (f32, f32),
}

impl ZoomAnim {
    /// The camera at `elapsed_seconds` and whether the animation is complete.
    pub(crate) fn sample(&self, elapsed_seconds: f32) -> (Camera, bool) {
        let progress = (elapsed_seconds / ZOOM_ANIM_SECONDS).clamp(0.0, 1.0);
        let eased = 1.0 - (1.0 - progress).powi(3);
        let camera = Camera {
            x: self.from.x + (self.target.x - self.from.x) * eased,
            y: self.from.y + (self.target.y - self.from.y) * eased,
            zoom: self.from.zoom + (self.target.zoom - self.from.zoom) * eased,
        };
        (camera, progress >= 1.0)
    }
}

#[cfg(test)]
mod zoom_anim_tests {
    use super::{Camera, ZoomAnim};

    fn anim() -> ZoomAnim {
        ZoomAnim {
            from: Camera {
                x: 0.0,
                y: 0.0,
                zoom: 1.0,
            },
            target: Camera {
                x: 100.0,
                y: -50.0,
                zoom: 2.0,
            },
            started: std::time::Instant::now(),
            viewport: (800.0, 600.0),
        }
    }

    #[test]
    fn sampling_stays_between_the_endpoints_and_completes() {
        let anim = anim();
        let (start, done) = anim.sample(0.0);
        assert_eq!(start, anim.from);
        assert!(!done);
        let (mid, done) = anim.sample(super::ZOOM_ANIM_SECONDS / 2.0);
        assert!(!done);
        assert!(mid.zoom > 1.0 && mid.zoom < 2.0, "mid={mid:?}");
        assert!(mid.x > 0.0 && mid.x < 100.0);
        let (end, done) = anim.sample(super::ZOOM_ANIM_SECONDS);
        assert!(done);
        assert_eq!(end, anim.target);
    }

    #[test]
    fn overshooting_elapsed_time_clamps_to_the_target() {
        let anim = anim();
        let (end, done) = anim.sample(10.0);
        assert!(done);
        assert_eq!(end, anim.target);
    }
}
