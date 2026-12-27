//! Capture surface for an option-bar slider. A plain `div` receives
//! `on_mouse_move`/`on_mouse_up` only while its hitbox is hovered, so a drag
//! released outside the track would be lost. This element inserts a hitbox,
//! captures it on left-down, and routes move/up through the capture.
//!
//! The file also holds `track_focus_and_keys`, because a track's pointer host and
//! its keyboard host have to agree about the same handle or one of them focuses a
//! node the other never renders.

use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::{
    AnyElement, App, Bounds, Context, DispatchPhase, Element, ElementId, FocusHandle,
    GlobalElementId, Hitbox, HitboxBehavior, InspectorElementId, IntoElement, KeyDownEvent,
    LayoutId, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, WeakEntity,
    Window, point, px, size,
};

use crate::components::ui;
use gpui_kit::prelude::*;

pub(crate) struct BarSliderSurface {
    visual: AnyElement,
    app: WeakEntity<crate::app::App>,
    target: crate::state::SliderTarget,
    bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    capture: crate::state::SliderCaptureCell,
    focus: Option<gpui_kit::FocusHandle>,
    enabled: bool,
}

impl BarSliderSurface {
    pub(crate) fn new(
        visual: impl IntoElement,
        app: WeakEntity<crate::app::App>,
        target: crate::state::SliderTarget,
        bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
        capture: crate::state::SliderCaptureCell,
        focus: Option<gpui_kit::FocusHandle>,
    ) -> Self {
        Self {
            visual: visual.into_any_element(),
            app,
            target,
            bounds,
            capture,
            focus,
            enabled: true,
        }
    }

    /// A dimmed track keeps its look but takes no focus or pointer capture.
    pub(crate) fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }
}

impl IntoElement for BarSliderSurface {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for BarSliderSurface {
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
        // Thin track, native target: the hitbox never drops below 24px tall.
        window.insert_hitbox(slider_hit_bounds(bounds), HitboxBehavior::Normal)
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
        self.bounds.set(Some(bounds));
        if !self.enabled {
            self.visual.paint(window, cx);
            return;
        }

        let down_hitbox = hitbox.clone();
        let down_app = self.app.clone();
        let down_target = self.target;
        let down_capture = Rc::clone(&self.capture);
        let down_focus = self.focus.clone();
        window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
            if phase != DispatchPhase::Bubble
                || event.button != MouseButton::Left
                || !down_hitbox.is_hovered_at(event.position, window)
            {
                return;
            }
            let allowed = down_app.upgrade().is_some_and(|app| {
                let app = app.read(cx);
                app.state.read(cx).slider_target_allowed(down_target)
            });
            if !allowed {
                return;
            }
            if let Some(current) = window.captured_hitbox() {
                if down_capture.get().map(|capture| capture.hitbox_id) != Some(current) {
                    return;
                }
                window.release_pointer();
            }
            if down_target == crate::state::SliderTarget::CropStraighten && event.click_count > 1 {
                if let Some(handle) = down_focus.as_ref() {
                    window.focus(handle, cx);
                }
                if let Some(app) = down_app.upgrade() {
                    app.update(cx, |app, cx| app.set_crop_rotation(0.0, cx));
                }
                return;
            }
            // Focus first: the canvas focus-out handler must not cancel this drag.
            if let Some(handle) = down_focus.as_ref() {
                window.focus(handle, cx);
            }
            window.capture_pointer(down_hitbox.id);
            down_capture.set(Some(crate::state::SliderCapture {
                target: down_target,
                hitbox_id: down_hitbox.id,
            }));
            if let Some(app) = down_app.upgrade() {
                app.update(cx, |app, cx| {
                    app.slider_pointer_down_for(
                        down_target,
                        f32::from(event.position.x),
                        window,
                        cx,
                    );
                });
            }
        });

        let move_app = self.app.clone();
        let move_target = self.target;
        let move_capture = Rc::clone(&self.capture);
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, _cx| {
            if phase != DispatchPhase::Bubble {
                return;
            }
            if !owns_capture(window, &move_capture, move_target) {
                if clear_lost_capture(window, &move_capture, move_target)
                    && let Some(app) = move_app.upgrade()
                {
                    app.update(_cx, |app, cx| app.slider_pointer_up(cx));
                }
                return;
            }
            if let Some(app) = move_app.upgrade() {
                app.update(_cx, |app, cx| {
                    app.slider_pointer_move_for(
                        move_target,
                        f32::from(event.position.x),
                        window,
                        cx,
                    );
                });
            }
        });

        let up_app = self.app.clone();
        let up_capture = Rc::clone(&self.capture);
        let up_target = self.target;
        window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
            if phase != DispatchPhase::Bubble {
                return;
            }
            if !owns_capture(window, &up_capture, up_target) {
                if clear_lost_capture(window, &up_capture, up_target)
                    && let Some(app) = up_app.upgrade()
                {
                    app.update(cx, |app, cx| app.slider_pointer_up(cx));
                }
                return;
            }
            up_capture.set(None);
            window.release_pointer();
            if let Some(app) = up_app.upgrade() {
                let _ = event;
                app.update(cx, |app, cx| app.slider_pointer_up(cx));
            }
        });

        self.visual.paint(window, cx);
    }
}

/// Give a track its focus and keys: the shared band and arrow handler.
pub(crate) fn track_focus_and_keys<E>(
    track: E,
    focus: &Option<FocusHandle>,
    target: crate::state::SliderTarget,
    cx: &Context<crate::app::App>,
) -> E
where
    E: InteractiveElement + StatefulInteractiveElement,
{
    let Some(handle) = focus.as_ref() else {
        return track;
    };
    ui::tabbable_focus(track, handle)
        .key_context("Slider")
        .on_key_down(cx.listener(move |app, event: &KeyDownEvent, _window, cx| {
            app.slider_key(target, event, cx);
        }))
}

/// The pointer target around a thin track: wider by half a thumb, at least 24px tall.
pub(crate) fn slider_hit_bounds(bounds: Bounds<Pixels>) -> Bounds<Pixels> {
    let visual_h = f32::from(bounds.size.height);
    let hit_h = (visual_h + 12.0).max(24.0);
    let grow_y = (hit_h - visual_h) / 2.0;
    Bounds::new(
        point(bounds.origin.x - px(6.0), bounds.origin.y - px(grow_y)),
        size(bounds.size.width + px(12.0), px(hit_h)),
    )
}

fn owns_capture(
    window: &Window,
    capture: &Cell<Option<crate::state::SliderCapture>>,
    target: crate::state::SliderTarget,
) -> bool {
    match capture.get() {
        Some(capture) => {
            capture.target == target && window.captured_hitbox() == Some(capture.hitbox_id)
        }
        None => false,
    }
}

fn clear_lost_capture(
    window: &Window,
    capture: &Cell<Option<crate::state::SliderCapture>>,
    target: crate::state::SliderTarget,
) -> bool {
    match capture.get() {
        Some(held) if held.target == target && window.captured_hitbox().is_none() => {
            capture.set(None);
            true
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::slider_hit_bounds;
    use gpui_kit::{Bounds, point, px, size};

    #[test]
    fn every_track_gets_a_target_at_least_24px_tall() {
        for track_h in [4.0, 12.0, 14.0, 18.0] {
            let track = Bounds::new(point(px(10.0), px(20.0)), size(px(120.0), px(track_h)));
            let hit = slider_hit_bounds(track);
            assert!(
                f32::from(hit.size.height) >= 24.0,
                "a {track_h}px track must still hit 24px, got {}",
                f32::from(hit.size.height)
            );
            assert_eq!(f32::from(hit.size.width), 132.0);
            let centre = f32::from(track.origin.y) + track_h / 2.0;
            let hit_centre = f32::from(hit.origin.y) + f32::from(hit.size.height) / 2.0;
            assert!((centre - hit_centre).abs() < 0.001);
        }
    }
}
