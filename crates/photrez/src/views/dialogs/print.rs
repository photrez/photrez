//! The Print Document dialog: a paper preview on the left and the print
//! inspector sections on the right, in the 1040x660 shell the capture shows.
//!
//! The layout is a paper viewport (document card, the white paper with
//! a dashed edge, a dashed document rectangle placed by the offsets) beside
//! the inspector (Printer Setup, Color Management, Position and Size) and a
//! footer with Show Paper White plus Cancel/Print. This view keeps that
//! structure and binds the controls to `AppState`; printing itself still goes
//! through the platform service.
use rust_i18n::t;

use gpui_kit::AnyElement;
use gpui_kit::component::scroll::ScrollableElement;

use super::*;

mod geometry;
mod position_size;
mod preview;
mod printer_setup;
mod quality;
mod widgets;
use geometry::*;
use position_size::*;
use preview::*;
use printer_setup::*;
pub(super) use quality::{effective_ppi, ppi_quality, printer_notice};
use widgets::*;

const DIALOG_W: f32 = 1040.0;
const DIALOG_H: f32 = 660.0;
const TITLE_H: f32 = 36.0;
const FOOTER_H: f32 = 44.0;
const LEFT_W: f32 = 657.0;
const PAD: f32 = 14.0;
const LABEL_W: f32 = 72.0;
const ROW_H: f32 = 26.0;
const HEADER_H: f32 = 38.0;
/// The print resolution the dialog treats as optimal: 300 PPI.
const PRINT_PPI: f64 = 300.0;

pub(super) fn render(
    state: &gpui_kit::Entity<crate::state::AppState>,
    document_size: Option<(u32, u32)>,
    cx: &Context<crate::app::App>,
) -> AnyElement {
    use crate::app::{active_print_papers, oriented_paper_mm, selected_print_paper};
    use crate::state::SliderTarget;

    let s = state.read(cx);
    let active_papers = active_print_papers(&s.print);
    let paper = s.print.paper.min(active_papers.len().saturating_sub(1));
    let selected_paper = selected_print_paper(&s.print);
    let copies = s.print.copies;
    let landscape = s.print.landscape;
    let printers = s.print.printers.clone();
    let print_error = s.print.error.clone();
    let printer = s.print.printer.min(printers.len().saturating_sub(1));
    let margins = s.print.margins_mm;
    let center = s.print.center_on_page;
    let scale_to_fit = s.print.scale_to_fit;
    let scale = s.print.scale_percent.clamp(10, 400);
    let unit = s.print.unit.clone();
    let unit_open = s.print.unit_open;
    let paper_open = s.print.paper_open;
    let printer_open = s.print.printer_open;
    let show_paper_white = s.print.show_paper_white;
    let position_open = s.print.position_open;
    let color_open = s.print.color_open;
    let scale_bounds = s.bounds.print_scale_slider.clone();
    let capture = s.bounds.slider_capture.clone();
    let scale_focus = s.slider_focus_for(SliderTarget::PrintScale);
    let num_field = s.num_field.clone();
    let sizes = paper_sizes_reported(s.print.papers.as_ref(), s.print.papers_error.as_deref());

    let (doc_w, doc_h) = document_size.unwrap_or((800, 600));
    let paper_name = selected_paper.name.as_str();
    let (page_w_mm, page_h_mm) = oriented_paper_mm(&selected_paper, landscape);

    let preview = page_preview(
        (page_w_mm, page_h_mm),
        (doc_w, doc_h),
        margins,
        center,
        scale_to_fit,
        scale,
    );

    let document_name = s.document_name.clone();
    let left = preview_column(
        preview,
        doc_w,
        doc_h,
        &document_name,
        paper_name,
        show_paper_white,
    );

    // ── Inspector ───────────────────────────────────────────────────────────
    let inspector = v_flex()
        .flex_1()
        .w_full()
        .min_w(px(0.0))
        .h_full()
        .min_h(px(0.0))
        .border_l(px(1.0))
        .border_color(color::BORDER)
        .px(px(PAD))
        .gap(px(12.0));
    let mut inspector = printer_setup(
        inspector,
        state,
        printers,
        print_error,
        printer,
        printer_open,
        copies,
        landscape,
        num_field.clone(),
        cx,
    );

    let color_state = state.clone();
    let color_header = header_row(
        &String::from(t!("dialogs.print.colorManagement")),
        &String::from(t!("dialogs.print.systemManaged")),
        color_open,
    )
    .id("print-color-header")
    .test_support()
    .on_click(
        cx.listener(move |_app, _: &gpui_kit::ClickEvent, _window, cx| {
            cx.stop_propagation();
            color_state.update(cx, |state, _| {
                state.print.color_open = !state.print.color_open
            });
            cx.notify();
        }),
    );
    inspector = inspector.child(color_header);
    if color_open {
        for (name, value) in [
            (
                String::from(t!("dialogs.print.docProfile")),
                "sRGB IEC61966-2.1".to_string(),
            ),
            (
                String::from(t!("dialogs.print.colorHandling")),
                String::from(t!("dialogs.print.printerManagesColors")),
            ),
            (
                String::from(t!("dialogs.print.renderingIntent")),
                String::from(t!("dialogs.print.perceptual")),
            ),
        ] {
            inspector = inspector.child(
                h_flex()
                    .w_full()
                    .justify_between()
                    .py(px(3.0))
                    .text_size(px(11.0))
                    .text_color(color::TEXT_DIM)
                    .child(name)
                    .child(value),
            );
        }
    }

    let inspector = position_size(
        inspector,
        state,
        position_open,
        paper,
        paper_open,
        unit,
        unit_open,
        margins,
        center,
        scale_to_fit,
        scale,
        scale_bounds,
        capture,
        scale_focus,
        doc_w,
        doc_h,
        preview,
        sizes,
        num_field,
        cx,
    );

    let cancel = dialog_action_button(
        &String::from(t!("common.cancel")),
        false,
        "print-cancel",
        cx.listener(|app, _: &gpui_kit::ClickEvent, _window, cx| {
            cx.stop_propagation();
            app.close_active_dialog(cx);
            cx.notify();
        }),
    )
    .into_any_element();
    let confirm = dialog_action_button(
        &String::from(t!("dialogs.print.printBtn")),
        true,
        "print-confirm",
        cx.listener(|app, _: &gpui_kit::ClickEvent, _window, cx| {
            cx.stop_propagation();
            app.print_now(cx);
        }),
    )
    .into_any_element();
    let paper_white_state = state.clone();
    let footer = h_flex()
        .h(px(FOOTER_H))
        .w_full()
        .flex_none()
        .items_center()
        .justify_between()
        .border_t(px(1.0))
        .border_color(color::BORDER)
        .bg(color::TOPBAR)
        .px(px(PAD))
        .child(div().w(px(240.0)).child(checkbox(
            "print-paper-white",
            "Show Paper White", // i18n-exempt: copy not in catalog
            show_paper_white,
            cx,
            move |_app, _: &gpui_kit::ClickEvent, _window, cx| {
                cx.stop_propagation();
                paper_white_state.update(cx, |state, _| {
                    state.print.show_paper_white = !state.print.show_paper_white
                });
                cx.notify();
            },
        )))
        .child(
            h_flex()
                .items_center()
                .gap(px(8.0))
                .child(cancel)
                .child(confirm),
        );

    let title = String::from(t!("dialogs.print.title"));
    let close =
        chrome::dialog_close_button(cx.listener(|app, _: &gpui_kit::ClickEvent, _window, cx| {
            cx.stop_propagation();
            app.close_active_dialog(cx);
        }));

    v_flex()
        .id("dialog-print")
        .test_support()
        .w(px(DIALOG_W))
        .h(px(DIALOG_H))
        .rounded(px(8.0))
        .border_1()
        .border_color(color::FIELD_BORDER)
        .bg(color::PANEL)
        .overflow_hidden()
        .shadow(vec![
            BoxShadow::new(px(0.0), px(12.0), hsla(0.0, 0.0, 0.0, 0.45)).blur_radius(px(32.0)),
        ])
        .child(
            h_flex()
                .id("dialog-drag-handle")
                .test_support()
                .h(px(TITLE_H))
                .w_full()
                .flex_none()
                .items_center()
                .justify_between()
                .border_b(px(1.0))
                .border_color(color::BORDER)
                .bg(color::TOPBAR)
                .px(px(12.0))
                .on_mouse_down(
                    gpui_kit::MouseButton::Left,
                    cx.listener(
                        move |_app, event: &gpui_kit::MouseDownEvent, _window, _cx| {
                            super::drag::start_drag(super::DialogId::Print, event.position);
                        },
                    ),
                )
                .child(
                    h_flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(crate::views::title_bar::logo(18.0))
                        .child(
                            div()
                                .text_size(px(12.0))
                                .font_weight(FontWeight(600.))
                                .text_color(color::TEXT)
                                .child(title),
                        ),
                )
                .child(close),
        )
        .child(
            h_flex()
                .id("print-body")
                .test_support()
                .flex_1()
                .w_full()
                .overflow_hidden()
                // Triggers stop their own clicks; a click here closes any list.
                .on_click(cx.listener(|app, _: &gpui_kit::ClickEvent, _window, cx| {
                    let open = {
                        let state = app.state.read(cx);
                        state.print.paper_open || state.print.unit_open || state.print.printer_open
                    };
                    if open {
                        app.state
                            .update(cx, |state, _| state.clear_dialog_transient_selectors());
                        cx.notify();
                    }
                }))
                .child(left)
                .child(
                    div()
                        .id("print-inspector-frame")
                        .test_support()
                        .flex_1()
                        .min_w(px(0.0))
                        .min_h(px(0.0))
                        .h_full()
                        .overflow_hidden()
                        .child(inspector.overflow_y_scrollbar().id("print-inspector")),
                ),
        )
        .child(footer)
        .into_any_element()
}
