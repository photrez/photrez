//! The Print dialog's paper preview column: the document card, the paper with
//! its dashed edge, and the dashed document rectangle placed by the offsets.

#![allow(clippy::missing_const_for_thread_local)]

use std::cell::RefCell;
use std::sync::Arc;

use gpui_kit::{ObjectFit, Pixels, Point, RenderImage, img};

use super::*;

#[derive(Clone, Copy)]
struct PreviewDrag {
    start: Point<Pixels>,
    initial_left_mm: f64,
    initial_top_mm: f64,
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
        .absolute()
        .left(px(doc_x))
        .top(px(doc_y))
        .w(px(doc_px_w))
        .h(px(doc_px_h))
        .overflow_hidden()
        .border_1()
        .border_dashed()
        .border_color(color::ACCENT)
        .cursor_grab()
        .on_mouse_down(
            gpui_kit::MouseButton::Left,
            cx.listener(move |_app, event: &gpui_kit::MouseDownEvent, _window, cx| {
                cx.stop_propagation();
                PREVIEW_DRAG.with(|slot| {
                    *slot.borrow_mut() = Some(PreviewDrag {
                        start: event.position,
                        initial_left_mm: left_mm,
                        initial_top_mm: top_mm,
                    });
                });
            }),
        );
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
        .child(doc_box);

    let drag_state = state.clone();
    v_flex()
        .w(px(LEFT_W))
        .flex_none()
        .h_full()
        .items_center()
        .p(px(PAD))
        .gap(px(10.0))
        .on_mouse_move(
            cx.listener(move |_app, event: &gpui_kit::MouseMoveEvent, _window, cx| {
                if event.pressed_button != Some(gpui_kit::MouseButton::Left) {
                    clear_preview_drag();
                    return;
                }
                let Some(drag) = PREVIEW_DRAG.with(|slot| *slot.borrow()) else {
                    return;
                };
                if mm_to_px <= 0.0 {
                    return;
                }
                let dx_mm = f64::from(f32::from(event.position.x - drag.start.x)) / mm_to_px;
                let dy_mm = f64::from(f32::from(event.position.y - drag.start.y)) / mm_to_px;
                let min_left = (paper_w_mm - width_mm - 10.0).min(-10.0);
                let max_left = (paper_w_mm - width_mm + 10.0).max(10.0);
                let min_top = (paper_h_mm - height_mm - 10.0).min(-10.0);
                let max_top = (paper_h_mm - height_mm + 10.0).max(10.0);
                let next_left = ((drag.initial_left_mm + dx_mm).clamp(min_left, max_left) * 10.0)
                    .round()
                    / 10.0;
                let next_top =
                    ((drag.initial_top_mm + dy_mm).clamp(min_top, max_top) * 10.0).round() / 10.0;
                drag_state.update(cx, |state, _| {
                    state.print.center_on_page = false;
                    state.print.left_offset_mm = next_left;
                    state.print.top_offset_mm = next_top;
                });
                cx.notify();
            }),
        )
        .capture_any_mouse_up(
            cx.listener(|_app, _: &gpui_kit::MouseUpEvent, _window, _cx| {
                clear_preview_drag();
            }),
        )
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
