//! Capture surfaces for the Navigator: its zoom track and its drag-to-pan
//! preview. A plain `div` receives `on_mouse_move` only while hovered, so a
//! drag released outside would be lost; this element inserts a hitbox,
//! captures it on left-down, and routes move and release through the capture.
//! The values live in `App` (`set_zoom_from_x`, `navigator_pan_to`,
//! `navigator_drag_to`), so this element carries no math of its own.

use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::{
    AnyElement, App, Bounds, DispatchPhase, Element, ElementId, FocusHandle, GlobalElementId,
    Hitbox, HitboxBehavior, HitboxId, InspectorElementId, IntoElement, LayoutId, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, WeakEntity, Window,
};

/// What a captured drag drives.
#[derive(Clone)]
pub(crate) enum DragTarget {
    /// The Navigator zoom track, mapping pointer x to zoom.
    ZoomTrack {
        bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
        focus: Option<FocusHandle>,
    },
    /// The Navigator preview, centring the camera under the pointer.
    NavigatorPan,
}

pub(crate) struct PointerCaptureSurface {
    visual: AnyElement,
    app: WeakEntity<crate::app::App>,
    capture: Rc<Cell<Option<HitboxId>>>,
    target: DragTarget,
}

impl PointerCaptureSurface {
    pub(crate) fn new(
        visual: impl IntoElement,
        app: WeakEntity<crate::app::App>,
        capture: Rc<Cell<Option<HitboxId>>>,
        target: DragTarget,
    ) -> Self {
        Self {
            visual: visual.into_any_element(),
            app,
            capture,
            target,
        }
    }
}

impl IntoElement for PointerCaptureSurface {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for PointerCaptureSurface {
    type RequestLayoutState = ();
    type PrepaintState = Hitbox;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        (self.visual.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        self.visual.prepaint(window, cx);
        let hit_bounds = match &self.target {
            DragTarget::ZoomTrack { .. } => zoom_hit_bounds(bounds),
            DragTarget::NavigatorPan => bounds,
        };
        window.insert_hitbox(hit_bounds, HitboxBehavior::Normal)
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        hitbox: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        if let DragTarget::ZoomTrack { bounds: track, .. } = &self.target {
            track.set(Some(bounds));
        }

        let down_hitbox = hitbox.clone();
        let down_app = self.app.clone();
        let down_capture = Rc::clone(&self.capture);
        let down_target = self.target.clone();
        window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
            if phase != DispatchPhase::Bubble
                || event.button != MouseButton::Left
                || !down_hitbox.is_hovered_at(event.position, window)
            {
                return;
            }
            if let Some(current) = window.captured_hitbox() {
                if down_capture.get() != Some(current) {
                    return;
                }
                window.release_pointer();
            }
            // A modal dialog owns the input: the surface behind it takes no drag.
            let blocked = down_app
                .upgrade()
                .is_some_and(|app| app.update(cx, |app, cx| app.modal_input_active(cx)));
            if blocked {
                return;
            }
            if let Some(app) = down_app.upgrade() {
                let accepted = app.update(cx, |app, cx| match down_target.clone() {
                    DragTarget::ZoomTrack { .. } => {
                        app.set_zoom_from_x(f32::from(event.position.x), cx);
                        true
                    }
                    DragTarget::NavigatorPan => app.navigator_pan_to(event.position, cx),
                });
                // A rejected press arms no drag: the pointer stays free.
                if accepted {
                    if let DragTarget::ZoomTrack {
                        focus: Some(handle),
                        ..
                    } = &down_target
                    {
                        window.focus(handle, cx);
                    }
                    window.capture_pointer(down_hitbox.id);
                    down_capture.set(Some(down_hitbox.id));
                }
            }
        });

        let move_app = self.app.clone();
        let move_capture = Rc::clone(&self.capture);
        let move_target = self.target.clone();
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
            if phase != DispatchPhase::Bubble || !owns_capture(window, &move_capture) {
                return;
            }
            if event.pressed_button != Some(MouseButton::Left) {
                move_capture.set(None);
                window.release_pointer();
                return;
            }
            if let Some(app) = move_app.upgrade() {
                let blocked = app.update(cx, |app, cx| app.modal_input_active(cx));
                if blocked {
                    window.release_pointer();
                    move_capture.set(None);
                    return;
                }
                app.update(cx, |app, cx| match move_target.clone() {
                    DragTarget::ZoomTrack { .. } => {
                        app.set_zoom_from_x(f32::from(event.position.x), cx);
                    }
                    DragTarget::NavigatorPan => {
                        let _ = app.navigator_drag_to(event.position, cx);
                    }
                });
            }
        });

        let up_capture = Rc::clone(&self.capture);
        window.on_mouse_event(move |event: &MouseUpEvent, phase, window, _cx| {
            if phase != DispatchPhase::Bubble || !owns_capture(window, &up_capture) {
                return;
            }
            let _ = event;
            up_capture.set(None);
            window.release_pointer();
        });

        self.visual.paint(window, cx);
    }
}

/// The zoom track's target: a 24px band centred on the 14px row.
pub(crate) fn zoom_hit_bounds(bounds: Bounds<Pixels>) -> Bounds<Pixels> {
    let visual_h = f32::from(bounds.size.height);
    let hit_h = visual_h.max(24.0);
    let grow_y = (hit_h - visual_h) / 2.0;
    Bounds::new(
        gpui_kit::point(bounds.origin.x, bounds.origin.y - gpui_kit::px(grow_y)),
        gpui_kit::size(bounds.size.width, gpui_kit::px(hit_h)),
    )
}

/// Whether this surface's capture is the one the window currently routes to,
/// the same guard the option bar's slider surface uses.
fn owns_capture(window: &Window, capture: &Cell<Option<HitboxId>>) -> bool {
    let Some(captured) = capture.get() else {
        return false;
    };
    window.captured_hitbox() == Some(captured)
}

#[cfg(test)]
mod tests {
    use super::zoom_hit_bounds;
    use gpui_kit::{Bounds, point, px, size};

    #[test]
    fn the_zoom_track_hits_a_24px_band_around_its_14px_row() {
        let track = Bounds::new(point(px(4.0), px(100.0)), size(px(200.0), px(14.0)));
        let hit = zoom_hit_bounds(track);
        assert_eq!(f32::from(hit.size.height), 24.0);
        assert_eq!(f32::from(hit.origin.y), 95.0);
        assert_eq!(f32::from(hit.size.width), 200.0);
    }
}
