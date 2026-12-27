//! The Print dialog's paper preview column: the document card, the paper with
//! its dashed edge, and the dashed document rectangle placed by the offsets.

#![allow(clippy::missing_const_for_thread_local)]

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::{
    AnyElement, App as GpuiApp, Bounds, DispatchPhase, Element, ElementId, Entity, GlobalElementId,
    Hitbox, HitboxBehavior, InspectorElementId, IntoElement, LayoutId, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, ObjectFit, Pixels, Point, RenderImage, WeakEntity, Window, img,
};

use super::*;

#[derive(Clone, Copy)]
struct PreviewDrag {
    start: Point<Pixels>,
    initial_left_mm: f64,
    initial_top_mm: f64,
}

#[derive(Clone, Copy)]
struct PreviewDragMetrics {
    mm_to_px: f64,
    paper_w_mm: f64,
    paper_h_mm: f64,
    width_mm: f64,
    height_mm: f64,
    left_mm: f64,
    top_mm: f64,
}

thread_local! {
    static PREVIEW_IMAGE: RefCell<Option<Arc<RenderImage>>> = const { RefCell::new(None) };
    static PREVIEW_DRAG: RefCell<Option<PreviewDrag>> = const { RefCell::new(None) };
}

pub(crate) fn set_preview_image(image: Option<Arc<RenderImage>>) {
    PREVIEW_IMAGE.with(|slot| *slot.borrow_mut() = image);
}

fn current_preview_image() -> Option<Arc<RenderImage>> {
    PREVIEW_IMAGE.with(|slot| slot.borrow().clone())
}

pub(crate) fn clear_preview_drag() {
    PREVIEW_DRAG.with(|slot| *slot.borrow_mut() = None);
}

fn owns_preview_capture(window: &Window, capture: &crate::state::CaptureCell) -> bool {
    capture
        .get()
        .is_some_and(|id| window.captured_hitbox() == Some(id))
}

struct PreviewDragSurface {
    visual: AnyElement,
    app: WeakEntity<crate::app::App>,
    state: Entity<crate::state::AppState>,
    capture: crate::state::CaptureCell,
    metrics: PreviewDragMetrics,
}

impl PreviewDragSurface {
    fn new(
        visual: impl IntoElement,
        app: WeakEntity<crate::app::App>,
        state: Entity<crate::state::AppState>,
        capture: crate::state::CaptureCell,
        metrics: PreviewDragMetrics,
    ) -> Self {
        Self {
            visual: visual.into_any_element(),
            app,
            state,
            capture,
            metrics,
        }
    }
}

impl IntoElement for PreviewDragSurface {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}

impl Element for PreviewDragSurface {
    type RequestLayoutState = ();
    type PrepaintState = Hitbox;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut GpuiApp,
    ) -> (LayoutId, ()) {
        (self.visual.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut GpuiApp,
    ) -> Hitbox {
        self.visual.prepaint(window, cx);
        window.insert_hitbox(bounds, HitboxBehavior::Normal)
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _: &mut (),
        hitbox: &mut Hitbox,
        window: &mut Window,
        cx: &mut GpuiApp,
    ) {
        let metrics = self.metrics;
        let down_hitbox = hitbox.clone();
        let down_capture = Rc::clone(&self.capture);
        window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
            if phase != DispatchPhase::Bubble
                || event.button != MouseButton::Left
                || !down_hitbox.contains(&event.position)
            {
                return;
            }
            if let Some(current) = window.captured_hitbox() {
                if down_capture.get() != Some(current) {
                    return;
                }
                window.release_pointer();
            }
            cx.stop_propagation();
            window.capture_pointer(down_hitbox.id);
            down_capture.set(Some(down_hitbox.id));
            PREVIEW_DRAG.with(|slot| {
                *slot.borrow_mut() = Some(PreviewDrag {
                    start: event.position,
                    initial_left_mm: metrics.left_mm,
                    initial_top_mm: metrics.top_mm,
                });
            });
        });

        let move_capture = Rc::clone(&self.capture);
        let move_state = self.state.clone();
        let move_app = self.app.clone();
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
            if phase != DispatchPhase::Bubble || !owns_preview_capture(window, &move_capture) {
                return;
            }
            if event.pressed_button != Some(MouseButton::Left)
                || move_state.read(cx).active_dialog != Some(crate::state::DialogId::Print)
            {
                move_capture.set(None);
                window.release_pointer();
                clear_preview_drag();
                return;
            }
            let Some(drag) = PREVIEW_DRAG.with(|slot| *slot.borrow()) else {
                move_capture.set(None);
                window.release_pointer();
                return;
            };
            if metrics.mm_to_px <= 0.0 {
                return;
            }
            let dx_mm = f64::from(f32::from(event.position.x - drag.start.x)) / metrics.mm_to_px;
            let dy_mm = f64::from(f32::from(event.position.y - drag.start.y)) / metrics.mm_to_px;
            let min_left = (metrics.paper_w_mm - metrics.width_mm - 10.0).min(-10.0);
            let max_left = (metrics.paper_w_mm - metrics.width_mm + 10.0).max(10.0);
            let min_top = (metrics.paper_h_mm - metrics.height_mm - 10.0).min(-10.0);
            let max_top = (metrics.paper_h_mm - metrics.height_mm + 10.0).max(10.0);
            let next_left =
                ((drag.initial_left_mm + dx_mm).clamp(min_left, max_left) * 10.0).round() / 10.0;
            let next_top =
                ((drag.initial_top_mm + dy_mm).clamp(min_top, max_top) * 10.0).round() / 10.0;
            move_state.update(cx, |state, _| {
                state.print.center_on_page = false;
                state.print.left_offset_mm = next_left;
                state.print.top_offset_mm = next_top;
            });
            if let Some(app) = move_app.upgrade() {
                app.update(cx, |_app, cx| cx.notify());
            }
        });

        let up_capture = Rc::clone(&self.capture);
        window.on_mouse_event(move |_: &MouseUpEvent, phase, window, _cx| {
            if phase != DispatchPhase::Bubble || !owns_preview_capture(window, &up_capture) {
                return;
            }
            up_capture.set(None);
            window.release_pointer();
            clear_preview_drag();
        });

        self.visual.paint(window, cx);
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn preview_column(
    state: &gpui_kit::Entity<crate::state::AppState>,
    preview: PagePreview,
    doc_w: u32,
    doc_h: u32,
    document_name: &str,
    paper_name: &str,
    show_paper_white: bool,
    preview_loading: bool,
    cx: &Context<crate::app::App>,
) -> Div {
    let paper_w_mm = preview.page_mm.0;
    let paper_h_mm = preview.page_mm.1;
    let PagePreview {
        page_w,
        page_h,
        mm_to_px,
        doc_px_w,
        doc_px_h,
        doc_x,
        doc_y,
        left_mm,
        top_mm,
        width_mm,
        height_mm,
        ..
    } = preview;

    let card = h_flex()
        .w_full()
        .items_center()
        .justify_center()
        .rounded(px(6.0))
        .border_1()
        .border_color(color::BORDER)
        .bg(color::FIELD)
        .p(px(10.0))
        .child(
            v_flex()
                .items_center()
                .child(
                    div()
                        .id("print-preview-doc-name")
                        .test_support()
                        .aria_label(document_name.to_string())
                        .text_size(px(11.5))
                        .font_weight(FontWeight(600.))
                        .text_color(color::TEXT)
                        .child(format!("{document_name} ({doc_w} \u{00d7} {doc_h} px)")),
                )
                .child(
                    div()
                        .mt(px(2.0))
                        .text_size(px(10.5))
                        .text_color(color::TEXT_DIM)
                        .child(format!(
                            "Paper: {paper_name} ({paper_w_mm:.0} mm \u{00d7} {paper_h_mm:.0} mm)"
                        )),
                ),
        );

    let mut doc_box = div()
        .id("print-preview-doc")
        .test_support()
        .size_full()
        .overflow_hidden()
        .border_1()
        .border_dashed()
        .border_color(color::ACCENT)
        .cursor_grab();
    if preview_loading {
        doc_box = doc_box.child(
            div()
                .id("print-preview-loading")
                .test_support()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(10.5))
                .text_color(color::TEXT_DIM)
                .child("Loading..."),
        );
    } else if let Some(image) = current_preview_image() {
        doc_box = doc_box.child(
            img(image)
                .id("print-preview-image")
                .object_fit(ObjectFit::Fill)
                .size_full()
                .test_support(),
        );
    }
    let preview_capture = Rc::clone(&state.read(cx).bounds.print_preview_capture);
    let doc_surface = div()
        .absolute()
        .left(px(doc_x))
        .top(px(doc_y))
        .w(px(doc_px_w))
        .h(px(doc_px_h))
        .child(PreviewDragSurface::new(
            doc_box,
            cx.entity().downgrade(),
            state.clone(),
            preview_capture,
            PreviewDragMetrics {
                mm_to_px,
                paper_w_mm,
                paper_h_mm,
                width_mm,
                height_mm,
                left_mm,
                top_mm,
            },
        ));

    let page = div()
        .id("print-preview-page")
        .test_support()
        .w(px(page_w))
        .h(px(page_h))
        .overflow_hidden()
        .border_1()
        .border_dashed()
        .border_color(color::BORDER)
        .bg(if show_paper_white {
            hsla(0.0, 0.0, 1.0, 1.0)
        } else {
            color::CANVAS
        })
        .relative()
        .child(doc_surface);

    v_flex()
        .w(px(LEFT_W))
        .flex_none()
        .h_full()
        .items_center()
        .p(px(PAD))
        .gap(px(10.0))
        .child(card)
        .child(
            div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .child(page),
        )
}
