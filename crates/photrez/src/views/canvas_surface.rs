//! Pointer surface for the canvas: it owns the hitbox that captures the mouse.
//!
//! A plain `div` receives `on_mouse_move`/`on_mouse_up` only while its hitbox is
//! hovered (`elements/div.rs`), so a fast stroke released outside the canvas
//! never commits. This element inserts its own hitbox, captures it on
//! mouse-down, and routes move/up through the capture. The wrapped surface
//! still owns focus, the `Canvas` key context, the cursor and the test id.
//!
//! The captured id is stored in a slot owned by the app: a repaint allocates a
//! fresh hitbox id, and the listeners registered by the new frame must keep
//! routing the capture that started on the old id.

use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::{
    AnyElement, App, Bounds, DispatchPhase, Element, ElementId, FileDropEvent, GlobalElementId,
    Hitbox, HitboxBehavior, HitboxId, InspectorElementId, IntoElement, LayoutId, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, WeakEntity, Window,
};

use crate::app::App as PhotrezApp;

pub(crate) struct CanvasPointerSurface {
    surface: AnyElement,
    app: WeakEntity<PhotrezApp>,
    bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    capture: Rc<Cell<Option<HitboxId>>>,
    doc_size: (u32, u32),
}

impl CanvasPointerSurface {
    pub(crate) fn new(
        surface: impl IntoElement,
        app: WeakEntity<PhotrezApp>,
        bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
        capture: Rc<Cell<Option<HitboxId>>>,
        doc_size: (u32, u32),
    ) -> Self {
        Self {
            surface: surface.into_any_element(),
            app,
            bounds,
            capture,
            doc_size,
        }
    }
}

impl IntoElement for CanvasPointerSurface {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for CanvasPointerSurface {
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
        (self.surface.request_layout(window, cx), ())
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
        self.surface.prepaint(window, cx);
        window.insert_hitbox(bounds, HitboxBehavior::Normal)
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

        let down_hitbox = hitbox.clone();
        let down_app = self.app.clone();
        let down_bounds = Rc::clone(&self.bounds);
        let down_capture = Rc::clone(&self.capture);
        let doc_size = self.doc_size;
        window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
            // `is_hovered_at` (not the geometric `contains`): a press on an
            // occluding panel above the canvas — a floating dropdown, the
            // dialog's chrome — belongs to that panel, not to the gesture.
            if phase != DispatchPhase::Bubble || !down_hitbox.is_hovered_at(event.position, window)
            {
                return;
            }
            if let Some(current) = window.captured_hitbox() {
                // A stale capture from a cancelled canvas gesture (Escape/tool
                // switch) is ours to replace; any other owner refuses the down.
                if down_capture.get() != Some(current) {
                    return;
                }
                window.release_pointer();
            }
            // A modal dialog owns the input: a press that lands on the canvas
            // behind it - the dialog's own titlebar press included - starts no
            // gesture and captures nothing.
            let blocked = down_app
                .upgrade()
                .is_some_and(|app| app.update(cx, |app, cx| app.modal_input_active(cx)));
            if blocked {
                return;
            }
            window.capture_pointer(down_hitbox.id);
            down_capture.set(Some(down_hitbox.id));
            if let Some(app) = down_app.upgrade() {
                app.update(cx, |app, cx| {
                    if app.state.read(cx).color_picker.is_none() {
                        window.focus(&app.canvas_focus_handle, cx);
                    }
                    app.canvas_pointer_down(event, &down_bounds, doc_size, cx);
                });
            }
        });

        let hover_app = self.app.clone();
        let hover_bounds = Rc::clone(&self.bounds);
        let hover_capture = Rc::clone(&self.capture);
        let hover_hitbox = hitbox.clone();
        let hover_doc = self.doc_size;
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
            if phase != DispatchPhase::Bubble {
                return;
            }
            // `is_hovered_at`, not the geometric rect: a popover above owns the pointer.
            let Some(app) = hover_app.upgrade() else {
                return;
            };
            if !hover_hitbox.is_hovered_at(event.position, window) {
                if owns_capture(window, &hover_capture)
                    && app.update(cx, |app, cx| {
                        app.canvas_drag_active() && !app.state.read(cx).overlay_owns_canvas()
                    })
                {
                    return;
                }
                app.update(cx, |app, cx| {
                    app.canvas_hover_end(cx);
                });
                // macOS hides through NSCursor; only Linux/FreeBSD use this flag.
                if cfg!(any(target_os = "linux", target_os = "freebsd")) {
                    cx.set_pointer_hidden(false);
                }
                return;
            }
            let hidden = app.update(cx, |app, cx| {
                // A popover that lets the move through still ends the hover first.
                if app.state.read(cx).overlay_owns_canvas() {
                    app.canvas_hover_end(cx);
                    return false;
                }
                app.canvas_hover(event, &hover_bounds, hover_doc, cx);
                app.system_pointer_hidden_for_gpui()
            });
            if cfg!(any(target_os = "linux", target_os = "freebsd")) {
                cx.set_pointer_hidden(hidden);
            }
        });

        let move_app = self.app.clone();
        let move_bounds = Rc::clone(&self.bounds);
        let move_capture = Rc::clone(&self.capture);
        let move_doc = self.doc_size;
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
            if phase != DispatchPhase::Bubble || !owns_capture(window, &move_capture) {
                return;
            }
            if let Some(app) = move_app.upgrade() {
                app.update(cx, |app, cx| {
                    // A dialog opened over an in-flight gesture cancels it on
                    // the first move, so the modal never drags a layer under
                    // the pointer.
                    if app.modal_input_active(cx) {
                        app.cancel_canvas_gesture(cx);
                        window.release_pointer();
                        move_capture.set(None);
                        return;
                    }
                    app.canvas_pointer_move(event, &move_bounds, move_doc, window, cx);
                });
            }
        });

        let up_app = self.app.clone();
        let up_bounds = Rc::clone(&self.bounds);
        let up_capture = Rc::clone(&self.capture);
        let up_hitbox = hitbox.clone();
        let up_doc = self.doc_size;
        window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
            if phase != DispatchPhase::Bubble || !owns_capture(window, &up_capture) {
                return;
            }
            up_capture.set(None);
            window.release_pointer();
            let outside = !up_hitbox.is_hovered_at(event.position, window);
            if let Some(app) = up_app.upgrade() {
                app.update(cx, |app, cx| {
                    if app.modal_input_active(cx) {
                        app.cancel_canvas_gesture(cx);
                    } else {
                        app.canvas_pointer_up(event, &up_bounds, up_doc, cx);
                    }
                    if outside {
                        app.canvas_hover_end(cx);
                    }
                });
            }
            if outside && cfg!(any(target_os = "linux", target_os = "freebsd")) {
                cx.set_pointer_hidden(false);
            }
        });

        let drop_app = self.app.clone();
        register_file_drop(window, drop_app);

        self.surface.paint(window, cx);
    }
}

/// Route OS file drops to the app. Registered from an element's `paint` because
/// `Window::on_mouse_event` is paint-only.
pub(crate) fn register_file_drop(window: &mut Window, drop_app: WeakEntity<PhotrezApp>) {
    window.on_mouse_event(move |event: &FileDropEvent, phase, _window, cx| {
        if phase != DispatchPhase::Bubble {
            return;
        }
        let Some(app) = drop_app.upgrade() else {
            return;
        };
        match event {
            FileDropEvent::Entered { paths, position } => app.update(cx, |app, _| {
                app.stage_dropped_paths(paths.paths().to_vec(), *position);
            }),
            FileDropEvent::Submit { .. } => app.update(cx, |app, cx| {
                app.submit_dropped_paths(cx);
            }),
            FileDropEvent::Exited | FileDropEvent::Ended => app.update(cx, |app, _| {
                app.clear_dropped_paths();
            }),
            FileDropEvent::Pending { .. } => {}
        }
    });
}

pub(crate) fn owns_capture(window: &Window, capture: &Cell<Option<HitboxId>>) -> bool {
    let Some(captured) = capture.get() else {
        return false;
    };
    window.captured_hitbox() == Some(captured)
}
