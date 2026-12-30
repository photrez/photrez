use super::*;
use rust_i18n::t;

/// Both stroke popovers share this width.
const STROKE_POPOVER_W: f32 = 224.0;

/// The stroke pill's dot: the active outline colour when on, neutral otherwise.
pub(super) fn stroke_dot(enabled: bool, color_value: [u8; 4]) -> Div {
    div()
        .size(px(DOT))
        .flex_shrink_0()
        .rounded_full()
        .border_1()
        .border_color(color::BORDER)
        .bg(stroke_dot_color(enabled, color_value))
}

/// The dot's fill, split out so the on/off mapping is assertable without a window.
fn stroke_dot_color(enabled: bool, color_value: [u8; 4]) -> gpui_kit::Hsla {
    if enabled {
        crate::palette::hsla(color_value)
    } else {
        color::FIELD_BORDER
    }
}

/// The stroke trigger pill shared by the Shape and Text bars; compact drops the caption.
pub(super) fn stroke_pill(
    id: &'static str,
    active: bool,
    width: f64,
    color_value: [u8; 4],
    compact: bool,
    cx: &Context<crate::app::App>,
    on_click: fn(&mut crate::app::App, &mut gpui_kit::Window, &mut Context<crate::app::App>),
) -> impl IntoElement {
    div()
        .id(id)
        .test_support()
        .h(px(CTRL_H))
        .when(compact, |el| el.w(px(82.0)))
        .when(!compact, |el| el.w(px(STROKE_PILL_W)))
        .flex_shrink_0()
        .h_flex()
        .items_center()
        .justify_between()
        .gap(px(GAP))
        .rounded(px(RADIUS))
        .border_1()
        .border_color(if active { color::ACCENT } else { color::BORDER })
        .bg(if active { ACCENT_20 } else { color::FIELD })
        .px(px(PILL_PX))
        .text_size(px(TEXT_SM))
        .font_weight(if active {
            FontWeight(600.)
        } else {
            FontWeight(500.)
        })
        .hover(move |el| if active { el } else { el.bg(ui::HOVER_FILL) })
        .on_click(
            cx.listener(move |app, _: &gpui_kit::ClickEvent, window, cx| on_click(app, window, cx)),
        )
        .child(ui::clip(
            h_flex()
                .items_center()
                .gap(px(GAP))
                .child(stroke_dot(active, color_value))
                .when(!compact, |el| {
                    el.child(div().text_color(color::TEXT_DIM).child("Stroke:")) // i18n-exempt: not in catalog (catalog has "Stroke" without colon)
                })
                .child(
                    div()
                        .w(px(if compact { 22.0 } else { STROKE_VAL_W }))
                        .flex_none()
                        .font_family(ui::FONT_MONO)
                        .text_color(if active { color::TEXT } else { color::TEXT_DIM })
                        .child(if active {
                            format!("{width:.0}px")
                        } else {
                            String::from(t!("common.off"))
                        }),
                ),
        ))
        .child(ui::pin(div().child(chevron_175())))
}

/// The shape bar's stroke pill; it toggles the popover, not the outline.
pub(super) fn shape_stroke_pill(
    enabled: bool,
    width: f64,
    color_value: [u8; 4],
    cx: &Context<crate::app::App>,
) -> impl IntoElement {
    stroke_pill(
        "opt-shape-stroke",
        enabled && width > 0.0,
        width,
        color_value,
        false,
        cx,
        crate::app::App::toggle_stroke_popover,
    )
}

/// The stroke pill plus, when open, its popover.
// Explicit stroke state and hit-test bounds keep popover construction readable.
#[allow(clippy::too_many_arguments)]
pub(in super::super) fn stroke_control(
    enabled: bool,
    width: f64,
    color_value: [u8; 4],
    open: bool,
    editing: Option<crate::text_edit::TextEditBuffer>,
    focus: Option<gpui_kit::FocusHandle>,
    panel_bounds: std::rc::Rc<std::cell::Cell<Option<gpui_kit::Bounds<gpui_kit::Pixels>>>>,
    cx: &Context<crate::app::App>,
) -> impl IntoElement {
    let mut wrapper =
        div()
            .relative()
            .flex_shrink_0()
            .child(shape_stroke_pill(enabled, width, color_value, cx));
    if open {
        wrapper = wrapper.child(gpui_kit::deferred(
            super::select_surface::SelectPanelSurface::new(
                stroke_popover(enabled, width, color_value, editing, focus, cx),
                panel_bounds,
            ),
        ));
    }
    wrapper
}

fn stroke_popover(
    enabled: bool,
    width: f64,
    color_value: [u8; 4],
    editing: Option<crate::text_edit::TextEditBuffer>,
    focus: Option<gpui_kit::FocusHandle>,
    cx: &Context<crate::app::App>,
) -> impl IntoElement {
    let body = div()
        .flex()
        .flex_col()
        .gap(px(GAP))
        .when(!enabled, |el| el.opacity(0.4))
        .child(stroke_color_row(
            "opt-stroke-color",
            color_value,
            enabled,
            crate::state::ColorTarget::ShapeStroke,
            crate::app::App::toggle_shape_stroke,
            cx,
        ))
        .child(
            h_flex()
                .items_center()
                .justify_between()
                .gap(px(GAP))
                .child(dim_span(&String::from(t!("common.width"))))
                .child(stroke_width_field(
                    "opt-stroke-width",
                    width,
                    editing,
                    focus,
                    begin_stroke_width,
                    cx,
                )),
        );
    stroke_popover_shell(
        "opt-stroke-popover",
        false,
        String::from(t!("tools.options.strokeOutline")),
        stroke_toggle("opt-stroke-enable", enabled, cx, |app, cx| {
            app.toggle_shape_stroke(cx);
        }),
        body,
    )
}

/// Opens the outline-width edit, or turns the outline on when the shape has none.
fn begin_stroke_width(
    app: &mut crate::app::App,
    window: &mut gpui_kit::Window,
    cx: &mut Context<crate::app::App>,
) {
    if app.state.read(cx).effective_shape_stroke() {
        app.begin_stroke_width_field(window, cx);
    } else {
        app.toggle_shape_stroke(cx);
    }
}

/// One shell for the Shape and Text stroke popovers: header, toggle and body.
pub(super) fn stroke_popover_shell(
    id: &'static str,
    align_right: bool,
    title: String,
    toggle: impl IntoElement,
    body: impl IntoElement,
) -> impl IntoElement {
    div()
        .id(id)
        .test_support()
        .absolute()
        .top(px(CTRL_H + 6.0))
        .when(align_right, |el| el.right(px(0.0)))
        .when(!align_right, |el| el.left(px(0.0)))
        .w(px(STROKE_POPOVER_W))
        .flex()
        .flex_col()
        .gap(px(GAP))
        .rounded(px(6.0))
        .border_1()
        .border_color(color::BORDER)
        .bg(color::PANEL)
        .p(px(PILL_PX))
        .occlude()
        .shadow(ui::shadow_popover())
        .child(
            h_flex()
                .items_center()
                .justify_between()
                .gap(px(GAP))
                .pb(px(GAP))
                .border_b_1()
                .border_color(color::BORDER)
                .child(
                    div()
                        .flex_1()
                        .text_size(px(TEXT_SM))
                        .font_weight(FontWeight(600.))
                        .text_color(color::TEXT)
                        .child(title),
                )
                .child(toggle),
        )
        .child(body)
}

/// The popover header's bare desktop checkbox.
pub(super) fn stroke_toggle(
    id: &'static str,
    enabled: bool,
    cx: &Context<crate::app::App>,
    on_click: impl Fn(&mut crate::app::App, &mut Context<crate::app::App>) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .test_support()
        .size(px(24.0))
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .rounded(px(4.0))
        .hover(|s| s.bg(ui::HOVER_FILL))
        .active(|s| s.bg(ui::PRESS_FILL))
        .on_click(cx.listener(move |app, _: &gpui_kit::ClickEvent, _window, cx| on_click(app, cx)))
        .child(if enabled {
            checked_box()
        } else {
            unchecked_box()
        })
}

/// A stroke popover's colour row; with the outline off the click runs `fallback`.
pub(super) fn stroke_color_row(
    id: &'static str,
    color_value: [u8; 4],
    enabled: bool,
    target: crate::state::ColorTarget,
    fallback: fn(&mut crate::app::App, &mut Context<crate::app::App>),
    cx: &Context<crate::app::App>,
) -> impl IntoElement {
    let swatch = if enabled {
        crate::palette::hsla(color_value)
    } else {
        color::FIELD_BORDER
    };
    h_flex()
        .items_center()
        .justify_between()
        .gap(px(GAP))
        .child(dim_span(&String::from(t!("common.color"))))
        .child(
            div()
                .id(id)
                .test_support()
                .h_flex()
                .h(px(CTRL_H))
                .items_center()
                .gap(px(GAP))
                .rounded(px(RADIUS))
                .border_1()
                .border_color(color::BORDER)
                .bg(color::FIELD)
                .px(px(FIELD_PX))
                .on_click(
                    cx.listener(move |app, _: &gpui_kit::ClickEvent, window, cx| {
                        if enabled {
                            app.open_color_picker(target, window, cx);
                        } else {
                            fallback(app, cx);
                        }
                    }),
                )
                .child(
                    div()
                        .size(px(12.0))
                        .flex_shrink_0()
                        .rounded(px(3.0))
                        .border_1()
                        .border_color(color::BORDER)
                        .bg(swatch),
                )
                .child(
                    div()
                        .font_family(ui::FONT_MONO)
                        .text_size(px(TEXT_SM))
                        .font_weight(FontWeight(600.))
                        .text_color(color::TEXT)
                        .child(crate::palette::to_hex(color_value).to_uppercase()),
                ),
        )
}

/// One stroke popover width field: live buffer, focus ring, key routing.
pub(super) fn stroke_width_field(
    id: &'static str,
    width: f64,
    editing: Option<crate::text_edit::TextEditBuffer>,
    focus: Option<gpui_kit::FocusHandle>,
    begin: fn(&mut crate::app::App, &mut gpui_kit::Window, &mut Context<crate::app::App>),
    cx: &Context<crate::app::App>,
) -> impl IntoElement {
    let active = editing.is_some();
    let value_child = match editing {
        Some(buffer) => div()
            .w(px(RADIUS_INPUT_W))
            .flex_none()
            .h_full()
            .flex()
            .items_center()
            .overflow_hidden()
            .child(crate::text_edit::inline_text_view(
                crate::text_edit::ActiveTextTarget::NumField(id),
                &buffer,
                crate::text_edit::InlineTextStyle {
                    font_family: ui::FONT_MONO,
                    font_size: TEXT_SM,
                    font_weight: FontWeight(600.),
                    text_color: color::TEXT,
                    centered: true,
                },
                cx,
            ))
            .into_any_element(),
        None => div()
            .w(px(RADIUS_INPUT_W))
            .flex_none()
            .overflow_hidden()
            .whitespace_nowrap()
            .text_center()
            .font_family(ui::FONT_MONO)
            .text_size(px(TEXT_SM))
            .font_weight(FontWeight(600.))
            .text_color(color::TEXT)
            .child(format!("{width:.0}"))
            .into_any_element(),
    };
    let mut field = h_flex()
        .id(id)
        .test_support()
        .h(px(CTRL_H))
        .flex_shrink_0()
        .items_center()
        .gap(px(ITEM_GAP))
        .overflow_hidden()
        .rounded(px(RADIUS))
        .border_1()
        .border_color(color::BORDER)
        .shadow(ui::ring_cue(active))
        .bg(color::FIELD)
        .px(px(FIELD_PX))
        .cursor(gpui_kit::CursorStyle::IBeam)
        .on_click(
            cx.listener(move |app, event: &gpui_kit::ClickEvent, window, cx| {
                if event.is_keyboard() {
                    return;
                }
                begin(app, window, cx);
            }),
        )
        .child(value_child)
        .child(dim_span("px")); // i18n-exempt: technical token (unit)
    if let Some(handle) = focus {
        field = ui::tabbable_focus(field, &handle)
            .key_context("NumField")
            .on_key_down(
                cx.listener(move |app, event: &gpui_kit::KeyDownEvent, window, cx| {
                    app.num_field_key_in_row(
                        id,
                        event,
                        window,
                        move |app, window, cx| {
                            begin(app, window, cx);
                        },
                        cx,
                    );
                }),
            );
    }
    field
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_stroke_dot_follows_the_active_outline_colour() {
        let red = [255, 0, 0, 255];
        assert_eq!(stroke_dot_color(true, red), crate::palette::hsla(red));
        assert_eq!(
            stroke_dot_color(false, red),
            color::FIELD_BORDER,
            "an off outline keeps the neutral dot"
        );
    }
}
