use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::{
    ActiveCursor, AnyElement, App, Bounds, DispatchPhase, Element, ElementId, FileDropEvent,
    GlobalElementId, Hitbox, HitboxBehavior, HitboxId, InspectorElementId, IntoElement, LayoutId,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, WeakEntity, Window,
};

use crate::app::App as PhotrezApp;

pub(crate) struct CanvasPointerBinding {
    pub(crate) capture: Rc<Cell<Option<HitboxId>>>,
    pub(crate) hitbox: Rc<Cell<Option<HitboxId>>>,
    pub(crate) active_cursor: ActiveCursor,
}

pub(crate) struct CanvasPointerSurface {
    surface: AnyElement,
    app: WeakEntity<PhotrezApp>,
    bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    capture: Rc<Cell<Option<HitboxId>>>,
    hitbox_slot: Rc<Cell<Option<HitboxId>>>,
    active_cursor: ActiveCursor,
    doc_size: (u32, u32),
}

impl CanvasPointerSurface {
    pub(crate) fn new(
        surface: impl IntoElement,
        app: WeakEntity<PhotrezApp>,
        bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
        binding: CanvasPointerBinding,
        doc_size: (u32, u32),
    ) -> Self {
        Self {
            surface: surface.into_any_element(),
            app,
            bounds,
            capture: binding.capture,
            hitbox_slot: binding.hitbox,
            active_cursor: binding.active_cursor,
            doc_size,
        }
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
        let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
        self.hitbox_slot.set(Some(hitbox.id));
        if owns_capture(window, &self.capture) {
            window.capture_pointer(hitbox.id);
            self.capture.set(Some(hitbox.id));
        }
        hitbox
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
        window.set_active_cursor(self.active_cursor, hitbox);

        let down_hitbox = hitbox.clone();
        let down_app = self.app.clone();
        let down_bounds = Rc::clone(&self.bounds);
        let down_capture = Rc::clone(&self.capture);
        let doc_size = self.doc_size;
        window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
            if phase != DispatchPhase::Bubble || !down_hitbox.is_hovered_at(event.position, window)
            {
                return;
            }
            if let Some(current) = window.captured_hitbox() {
                if down_capture.get() != Some(current) {
                    return;
                }
                window.release_pointer();
            }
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
                    app.canvas_pointer_down(event, &down_bounds, doc_size, Some(window), cx);
                    app.apply_canvas_cursor(Some(window), cx);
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
                    app.canvas_hover_end(Some(window), cx);
                });
                return;
            }
            app.update(cx, |app, cx| {
                if app.state.read(cx).overlay_owns_canvas() {
                    app.canvas_hover_end(Some(window), cx);
                    return;
                }
                app.canvas_hover(event, &hover_bounds, hover_doc, Some(window), cx);
            });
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
                    if app.modal_input_active(cx) {
                        app.cancel_canvas_gesture(cx);
                        window.release_pointer();
                        move_capture.set(None);
                        return;
                    }
                    app.canvas_pointer_move(event, &move_bounds, move_doc, window, cx);
                    app.apply_canvas_cursor(Some(window), cx);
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
                        app.canvas_pointer_up(event, &up_bounds, up_doc, Some(window), cx);
                    }
                    if outside {
                        app.canvas_hover_end(Some(window), cx);
                    } else {
                        app.apply_canvas_cursor(Some(window), cx);
                    }
                });
            }
        });

        let drop_app = self.app.clone();
        register_file_drop(window, drop_app);

        self.surface.paint(window, cx);
    }
}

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
