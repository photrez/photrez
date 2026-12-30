//! The Print dialog's Printer Setup section: the printer picker, its refresh
//! and notice rows, the copies row, and the orientation row.
use rust_i18n::t;

use super::*;

// One parameter per row value this section lays out; the dialog reads them once.
#[allow(clippy::too_many_arguments)]
pub(super) fn printer_setup(
    mut inspector: Div,
    state: &gpui_kit::Entity<crate::state::AppState>,
    printer_setup_open: bool,
    printers: Vec<String>,
    print_error: Option<String>,
    printer: usize,
    printer_open: bool,
    copies: u32,
    landscape: bool,
    num_field: Option<crate::state::NumFieldSession>,
    cx: &Context<crate::app::App>,
) -> Div {
    let setup_state = state.clone();
    let setup_header = header_row(
        &String::from(t!("dialogs.print.printerSetup")),
        &String::from(t!("dialogs.print.systemSpooler")),
        printer_setup_open,
    )
    .id("print-setup-header")
    .test_support()
    .on_click(
        cx.listener(move |_app, _: &gpui_kit::ClickEvent, _window, cx| {
            cx.stop_propagation();
            setup_state.update(cx, |state, _| {
                state.print.printer_setup_open = !state.print.printer_setup_open;
                if !state.print.printer_setup_open {
                    state.print.printer_open = false;
                }
            });
            cx.notify();
        }),
    );
    inspector = inspector.child(setup_header);
    if !printer_setup_open {
        return inspector;
    }

    let printer_name = printers.get(printer).cloned().unwrap_or_default();
    let toggle_state = state.clone();
    let trigger = field(
        "print-printer-trigger",
        printer_name,
        cx,
        move |_app, _: &gpui_kit::ClickEvent, _window, cx| {
            cx.stop_propagation();
            toggle_state.update(cx, |state, _| {
                state.print.printer_open = !state.print.printer_open;
                state.print.paper_open = false;
                state.print.unit_open = false;
            });
            cx.notify();
        },
    );
    let mut printer_field = div().relative().flex_1().child(trigger);
    if printer_open {
        let options = printers.clone();
        printer_field = printer_field.child(gpui_kit::deferred(
            crate::views::option_bar::SelectPanelSurface::new(
                crate::views::option_bar::controls::floating_options_panel(
                    "print-printer",
                    &options,
                    printer,
                    30.0,
                    0.0,
                    210.0,
                    cx,
                ),
                state.read(cx).bounds.print_select_panel.clone(),
            ),
        ));
    }
    inspector = inspector.child(
        h_flex()
            .w_full()
            .items_center()
            .gap(px(8.0))
            .py(px(6.0))
            .child(label(&String::from(t!("dialogs.print.printer"))))
            .child(printer_field)
            .child(
                div()
                    .id("print-refresh")
                    .test_support()
                    .h(px(ROW_H))
                    .w(px(24.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(4.0))
                    .border_1()
                    .border_color(color::FIELD_BORDER)
                    .hover(|style| style.bg(crate::components::ui::HOVER_FILL))
                    .active(|style| style.bg(crate::components::ui::PRESS_FILL))
                    .on_click(
                        cx.listener(move |app, _: &gpui_kit::ClickEvent, _window, cx| {
                            cx.stop_propagation();
                            app.refresh_printers(cx);
                            cx.notify();
                        }),
                    )
                    .child(
                        Icon::default()
                            .data(icons::ROTATE_CW)
                            .size(px(12.0))
                            .text_color(color::TEXT_DIM),
                    ),
            ),
    );
    if let Some(message) = printer_notice(print_error.as_deref(), printers.len()) {
        inspector = inspector.child(
            h_flex()
                .id("print-error")
                .test_support()
                .w_full()
                .items_center()
                .gap(px(6.0))
                .px(px(10.0))
                .py(px(6.0))
                .rounded(px(4.0))
                .border_1()
                .border_color(color::BORDER)
                .bg(color::ROSE_950.opacity(0.2))
                .child(
                    Icon::default()
                        .data(icons::CIRCLE)
                        .size(px(12.0))
                        .text_color(color::ROSE_400),
                )
                .child(
                    div()
                        .text_size(px(10.5))
                        .text_color(color::ROSE_400)
                        .child(message),
                ),
        );
    }

    let copies_label = String::from(t!("dialogs.print.copies"));
    inspector = inspector.child(
        h_flex()
            .w_full()
            .items_center()
            .gap(px(8.0))
            .py(px(6.0))
            .child(label(&copies_label))
            .child(num_box(
                "print-copies",
                &copies_label,
                72.0,
                copies.to_string(),
                super::widgets::NumFieldEdit {
                    session: num_field.as_ref(),
                    focus: state.read(cx).num_field_focus_for("print-copies"),
                },
                move |app, window, cx| {
                    app.begin_num_field("print-copies", copies as f64, window, cx);
                },
                cx,
            ))
            .child(div().flex_1())
            .child(
                div()
                    .id("print-settings")
                    .test_support()
                    .h(px(ROW_H))
                    .px(px(10.0))
                    .flex()
                    .items_center()
                    .rounded(px(4.0))
                    .border_1()
                    .border_color(color::FIELD_BORDER)
                    .bg(color::FIELD)
                    .text_size(px(11.0))
                    .text_color(color::TEXT)
                    .hover(|style| style.bg(crate::components::ui::HOVER_FILL))
                    .active(|style| style.bg(crate::components::ui::PRESS_FILL))
                    .on_click(cx.listener(|app, _: &gpui_kit::ClickEvent, _window, cx| {
                        cx.stop_propagation();
                        app.open_printer_properties(cx);
                    }))
                    .child(String::from(t!("dialogs.print.printerProps"))),
            ),
    );

    let portrait_state = state.clone();
    let landscape_state = state.clone();
    inspector = inspector.child(
        h_flex()
            .w_full()
            .items_center()
            .gap(px(8.0))
            .py(px(6.0))
            .child(label(&String::from(t!("dialogs.print.layout"))))
            .child(toggle(
                "print-orientation",
                &String::from(t!("dialogs.print.portrait")),
                !landscape,
                Some(page_glyph("print-portrait-glyph", false, !landscape)),
                cx,
                move |_app, _: &gpui_kit::ClickEvent, _window, cx| {
                    cx.stop_propagation();
                    portrait_state.update(cx, |state, _| state.print.landscape = false);
                    cx.notify();
                },
            ))
            .child(toggle(
                "print-orientation-landscape",
                &String::from(t!("dialogs.print.landscape")),
                landscape,
                Some(page_glyph("print-landscape-glyph", true, landscape)),
                cx,
                move |_app, _: &gpui_kit::ClickEvent, _window, cx| {
                    cx.stop_propagation();
                    landscape_state.update(cx, |state, _| state.print.landscape = true);
                    cx.notify();
                },
            )),
    );
    inspector
}
