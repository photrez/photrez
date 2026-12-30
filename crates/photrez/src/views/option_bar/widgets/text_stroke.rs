use super::*;
use rust_i18n::t;

/// The text bar's stroke pill; clicking toggles the
/// stroke popover, not the outline.
pub(super) fn text_stroke_pill(
    width: f64,
    color_value: [u8; 4],
    cx: &Context<crate::app::App>,
) -> impl IntoElement {
    stroke_pill(
        "opt-text-stroke",
        width > 0.0,
        width,
        color_value,
        true,
        cx,
        crate::app::App::toggle_text_stroke_popover,
    )
}

/// The text bar's stroke pill plus, when open, its popover.
// Field/slider focus and bounds remain distinct for their separate interactions.
#[allow(clippy::too_many_arguments)]
pub(in super::super) fn text_stroke_control(
    width: f64,
    color_value: [u8; 4],
    align: photrez_core::document::layer_params::TextStrokeAlign,
    open: bool,
    editing: Option<crate::text_edit::TextEditBuffer>,
    field_focus: Option<gpui_kit::FocusHandle>,
    slider_focus: Option<gpui_kit::FocusHandle>,
    panel_bounds: std::rc::Rc<std::cell::Cell<Option<gpui_kit::Bounds<gpui_kit::Pixels>>>>,
    slider_bounds: std::rc::Rc<std::cell::Cell<Option<gpui_kit::Bounds<gpui_kit::Pixels>>>>,
    capture: crate::state::SliderCaptureCell,
    cx: &Context<crate::app::App>,
) -> impl IntoElement {
    let mut wrapper =
        div()
            .relative()
            .flex_shrink_0()
            .child(text_stroke_pill(width, color_value, cx));
    if open {
        wrapper = wrapper.child(gpui_kit::deferred(
            super::select_surface::SelectPanelSurface::new(
                text_stroke_popover(
                    width,
                    color_value,
                    align,
                    editing,
                    field_focus,
                    slider_focus,
                    slider_bounds,
                    capture,
                    cx,
                ),
                panel_bounds,
            ),
        ));
    }
    wrapper
}

fn begin_text_stroke_width(
    app: &mut crate::app::App,
    window: &mut gpui_kit::Window,
    cx: &mut Context<crate::app::App>,
) {
    if app.effective_text_stroke_width(cx) > 0.0 {
        app.begin_text_stroke_width_field(window, cx);
    } else {
        app.toggle_text_stroke(cx);
    }
}

// The popover consumes each text-stroke control's state and interaction target directly.
#[allow(clippy::too_many_arguments)]
fn text_stroke_popover(
    width: f64,
    color_value: [u8; 4],
    align: photrez_core::document::layer_params::TextStrokeAlign,
    editing: Option<crate::text_edit::TextEditBuffer>,
    field_focus: Option<gpui_kit::FocusHandle>,
    slider_focus: Option<gpui_kit::FocusHandle>,
    slider_bounds: std::rc::Rc<std::cell::Cell<Option<gpui_kit::Bounds<gpui_kit::Pixels>>>>,
    capture: crate::state::SliderCaptureCell,
    cx: &Context<crate::app::App>,
) -> impl IntoElement {
    let enabled = width > 0.0;
    let width_row = h_flex()
        .items_center()
        .justify_between()
        .gap(px(GAP))
        .child(dim_span(&String::from(t!("common.width"))))
        .child(
            h_flex()
                .items_center()
                .gap(px(GAP))
                .child(text_stroke_stepper("opt-text-stroke-dec", "-", -1.0, cx))
                .child(stroke_width_field(
                    "opt-text-stroke-width",
                    width,
                    editing,
                    field_focus,
                    begin_text_stroke_width,
                    cx,
                ))
                .child(text_stroke_stepper("opt-text-stroke-inc", "+", 1.0, cx)),
        );

    let position_row = div()
        .flex()
        .flex_col()
        .gap(px(GAP))
        .child(dim_span(&String::from(t!("properties.position"))))
        .child(
            h_flex()
                .gap(px(2.0))
                .p(px(2.0))
                .rounded(px(RADIUS_SM))
                .border_1()
                .border_color(color::BORDER)
                .bg(color::BG)
                .shadow(vec![crate::components::ui::inset_well()])
                .child(text_stroke_position_segment(
                    "opt-text-stroke-outside",
                    String::from(t!("tools.options.strokeOutside")),
                    photrez_core::document::layer_params::TextStrokeAlign::Outside,
                    align == photrez_core::document::layer_params::TextStrokeAlign::Outside,
                    cx,
                ))
                .child(text_stroke_position_segment(
                    "opt-text-stroke-center",
                    String::from(t!("tools.options.strokeCenter")),
                    photrez_core::document::layer_params::TextStrokeAlign::Center,
                    align == photrez_core::document::layer_params::TextStrokeAlign::Center,
                    cx,
                ))
                .child(text_stroke_position_segment(
                    "opt-text-stroke-inside",
                    String::from(t!("tools.options.strokeInside")),
                    photrez_core::document::layer_params::TextStrokeAlign::Inside,
                    align == photrez_core::document::layer_params::TextStrokeAlign::Inside,
                    cx,
                )),
        );

    let body = div()
        .id("opt-text-stroke-body")
        .relative()
        .flex()
        .flex_col()
        .gap(px(GAP))
        .when(!enabled, |el| el.opacity(0.4))
        .on_click(cx.listener(|app, _: &gpui_kit::ClickEvent, _window, cx| {
            if app.effective_text_stroke_width(cx) == 0.0 {
                app.toggle_text_stroke(cx);
            }
        }))
        .child(width_row)
        .child(text_stroke_width_slider(
            width,
            slider_focus,
            slider_bounds,
            capture,
            cx,
        ))
        .child(stroke_color_row(
            "opt-text-stroke-color",
            color_value,
            enabled,
            crate::state::ColorTarget::TextStroke,
            crate::app::App::toggle_text_stroke,
            cx,
        ))
        .child(position_row);

    stroke_popover_shell(
        "opt-text-stroke-popover",
        true,
        String::from(t!("tools.options.strokeOutline")),
        stroke_toggle("opt-text-stroke-toggle", enabled, cx, |app, cx| {
            app.toggle_text_stroke(cx);
        }),
        body,
    )
}

fn text_stroke_stepper(
    id: &'static str,
    label: &'static str,
    delta: f64,
    cx: &Context<crate::app::App>,
) -> impl IntoElement {
    div()
        .id(id)
        .test_support()
        .size(px(20.0))
        .flex_shrink_0()
        .h_flex()
        .items_center()
        .justify_center()
        .rounded(px(3.0))
        .border_1()
        .border_color(color::BORDER)
        .bg(color::FIELD)
        .text_size(px(TEXT_SM))
        .font_weight(FontWeight(700.))
        .text_color(color::TEXT)
        .hover(|el| el.bg(ui::HOVER_FILL))
        .active(|el| el.bg(ui::PRESS_FILL))
        .on_click(
            cx.listener(move |app, _: &gpui_kit::ClickEvent, _window, cx| {
                if app.effective_text_stroke_width(cx) > 0.0 {
                    app.step_text_stroke(delta, cx);
                } else {
                    app.toggle_text_stroke(cx);
                }
            }),
        )
        .child(label)
}

fn text_stroke_width_slider(
    width: f64,
    focus: Option<gpui_kit::FocusHandle>,
    slider_bounds: std::rc::Rc<std::cell::Cell<Option<gpui_kit::Bounds<gpui_kit::Pixels>>>>,
    capture: crate::state::SliderCaptureCell,
    cx: &Context<crate::app::App>,
) -> impl IntoElement {
    let pct = width.clamp(0.0, 100.0) as f32;
    let visual = h_flex()
        .id("opt-text-stroke-slider")
        .test_support()
        .relative()
        .w_full()
        .items_center()
        .child(ui::slider(pct, None, ui::SliderKind::Default, true));
    let visual = super::slider_surface::track_focus_and_keys(
        visual,
        &focus,
        crate::state::SliderTarget::TextStrokeWidth,
        cx,
    );
    super::slider_surface::BarSliderSurface::new(
        visual,
        cx.entity().downgrade(),
        crate::state::SliderTarget::TextStrokeWidth,
        slider_bounds,
        capture,
        focus,
    )
}

fn text_stroke_position_segment(
    id: &'static str,
    label: String,
    value: photrez_core::document::layer_params::TextStrokeAlign,
    active: bool,
    cx: &Context<crate::app::App>,
) -> impl IntoElement {
    div()
        .id(id)
        .test_support()
        .flex_1()
        .h_flex()
        .items_center()
        .justify_center()
        .rounded(px(3.0))
        .py(px(4.0))
        .text_size(px(TEXT_XS))
        .font_weight(if active {
            FontWeight(700.)
        } else {
            FontWeight(600.)
        })
        .text_color(if active {
            color::ACCENT
        } else {
            color::TEXT_DIM
        })
        .when(active, |el| el.bg(color::FIELD))
        .on_click(
            cx.listener(move |app, _: &gpui_kit::ClickEvent, _window, cx| {
                if app.effective_text_stroke_width(cx) > 0.0 {
                    app.set_text_stroke_align(value, cx);
                } else {
                    app.toggle_text_stroke(cx);
                }
            }),
        )
        .child(label)
}
