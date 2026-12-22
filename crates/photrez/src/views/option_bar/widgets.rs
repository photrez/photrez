use super::*;
use crate::app::tool_settings::ToolFlag;
use rust_i18n::t;

mod stroke;
mod text;
mod text_stroke;

pub(super) use stroke::*;
pub(super) use text::*;
pub(super) use text_stroke::*;

fn toolbar_field(id: &'static str, fill: Option<Hsla>) -> Stateful<Div> {
    div()
        .id(id)
        .h(px(CTRL_H))
        .flex_shrink_0()
        .h_flex()
        .items_center()
        .rounded(px(RADIUS))
        .border_1()
        .border_color(color::BORDER)
        .bg(color::FIELD)
        .when_some(fill, |el, fill| {
            el.hover(move |s| s.bg(fill))
                .active(|s| s.bg(ui::PRESS_FILL))
        })
        .px(px(FIELD_PX))
}

#[derive(Clone, Copy)]
enum BarActionTone {
    Primary,
    Secondary,
}

fn bar_action_button(id: &'static str, label: String, tone: BarActionTone) -> Stateful<Div> {
    let (weight, text) = match tone {
        BarActionTone::Primary => (FontWeight(700.), color::WHITE),
        BarActionTone::Secondary => (FontWeight(600.), ZINC),
    };
    let button = div()
        .id(id)
        .h(px(CTRL_H))
        .flex_shrink_0()
        .h_flex()
        .items_center()
        .rounded(px(RADIUS))
        .border_1()
        .border_color(color::BORDER)
        .px(px(ACTION_PX))
        .text_size(px(TEXT_SM))
        .font_weight(weight)
        .text_color(text);
    let button = match tone {
        BarActionTone::Primary => button.bg(color::ACCENT_15).shadow(vec![
            BoxShadow::new(px(0.), px(1.), SHADOW_XS).blur_radius(px(2.)),
        ]),
        BarActionTone::Secondary => button,
    };
    button
        .hover(move |el| match tone {
            BarActionTone::Primary => el.bg(ACCENT_20),
            BarActionTone::Secondary => el.bg(color::FIELD),
        })
        .child(label)
}

/// One Move-bar transform cell: editable for X/Y/R, read-only for the size pair.
#[allow(clippy::too_many_arguments)] // one cell: its box, value and edit session stay positional
pub(super) fn transform_cell(
    id: &'static str,
    label: &'static str,
    width: f32,
    value: Option<f64>,
    locked: bool,
    suffix: &'static str,
    editing: Option<String>,
    focus: Option<gpui_kit::FocusHandle>,
    cx: &Context<crate::app::App>,
) -> gpui_kit::AnyElement {
    match value {
        Some(value) if !locked => transform_field(
            id,
            label,
            width,
            super::variants::selection_field_value(value),
            suffix,
            editing,
            focus,
            cx,
        )
        .into_any_element(),
        Some(value) => dimmed(editable_field_text(
            id,
            label,
            width,
            super::variants::selection_field_value(value),
            suffix,
        ))
        .into_any_element(),
        None => dimmed(editable_field(id, label, width, "0", suffix)).into_any_element(),
    }
}

pub(super) fn position_group(
    readout: Option<crate::state::LayerTransformReadout>,
    editing: impl Fn(&'static str) -> Option<String>,
    focus_for: impl Fn(&'static str) -> Option<gpui_kit::FocusHandle>,
    cx: &Context<crate::app::App>,
) -> impl IntoElement {
    let x_locked = readout.is_none_or(|readout| !readout.editable('x'));
    let y_locked = readout.is_none_or(|readout| !readout.editable('y'));
    h_flex()
        .flex_shrink_0()
        .items_center()
        .gap(px(ITEM_GAP))
        .child(transform_cell(
            "num-x",
            "X", // i18n-exempt: technical token (field label glyph)
            FIELD_W_XY,
            readout.map(|readout| readout.x),
            x_locked,
            "px", // i18n-exempt: technical token (field label glyph)
            editing("num-x"),
            focus_for("num-x"),
            cx,
        ))
        .child(transform_cell(
            "num-y",
            "Y", // i18n-exempt: technical token (field label glyph)
            FIELD_W_XY,
            readout.map(|readout| readout.y),
            y_locked,
            "px", // i18n-exempt: technical token (field label glyph)
            editing("num-y"),
            focus_for("num-y"),
            cx,
        ))
}

/// Read-only W/H cells; a typed size belongs to the Properties rows.
pub(super) fn size_group(readout: Option<crate::state::LayerTransformReadout>) -> impl IntoElement {
    let size = |value: Option<f64>| {
        value.map_or_else(|| "0".to_string(), |value| format!("{}", value.round()))
    };
    h_flex()
        .flex_shrink_0()
        .items_center()
        .gap(px(ITEM_GAP))
        .child(num_field(
            "W",
            FIELD_W_WH,
            size(readout.map(|r| r.width)),
            "px",
        )) // i18n-exempt: technical token (field label glyph)
        .child(num_field(
            "H",
            FIELD_W_WH,
            size(readout.map(|r| r.height)),
            "px",
        )) // i18n-exempt: technical token (field label glyph)
}

/// The brush size slider: gated behind `PAINT_SIZE_SLIDER`, wired to the live paint size.
pub(super) fn brush_size_slider(
    percent: f32,
    state: &gpui_kit::Entity<AppState>,
    cx: &Context<crate::app::App>,
) -> impl IntoElement {
    let (bounds, capture, focus) = {
        let s = state.read(cx);
        (
            s.bounds.brush_bar_size.clone(),
            s.bounds.slider_capture.clone(),
            s.slider_focus_for(crate::state::SliderTarget::BrushBarSize),
        )
    };
    let visual = h_flex()
        .id("opt-brush-size-slider")
        .test_support()
        .relative()
        .flex_shrink_0()
        .w(px(BRUSH_SLIDER_W))
        .h(px(BRUSH_SLIDER_H))
        .items_center()
        .child(ui::slider(percent, None, ui::SliderKind::BrushSize, true));
    let visual = super::slider_surface::track_focus_and_keys(
        visual,
        &focus,
        crate::state::SliderTarget::BrushBarSize,
        cx,
    );
    super::slider_surface::BarSliderSurface::new(
        visual,
        cx.entity().downgrade(),
        crate::state::SliderTarget::BrushBarSize,
        bounds,
        capture,
        focus,
    )
}

/// Uppercase `#RRGGBB` for the HEX badge and its copy action.
pub(super) fn hex_upper(color: [u8; 4]) -> String {
    format!("#{:02X}{:02X}{:02X}", color[0], color[1], color[2])
}

pub(super) fn fg_swatch_square(fg: [u8; 4]) -> Div {
    let mut shadows = vec![ring_white_20()];
    shadows.extend(shadow_sm_layers());
    div()
        .size(px(ICON_LG))
        .flex_shrink_0()
        .rounded(px(RADIUS_SM))
        .border_1()
        .border_color(color::BORDER)
        .bg(crate::palette::hsla(fg))
        .shadow(shadows)
}

/// The "click to copy HEX" badge: shows the live foreground and copies it.
pub(super) fn hex_badge(fg: [u8; 4], cx: &Context<crate::app::App>) -> impl IntoElement {
    let hex = hex_upper(fg);
    let copy_hex = hex.clone();
    toolbar_field("opt-copy-hex", Some(ui::HOVER_FILL))
        .test_support()
        .gap(px(GAP))
        .px(px(PILL_PX))
        .text_size(px(TEXT_SM))
        .font_weight(FontWeight(600.))
        .text_color(color::WHITE)
        .on_click(
            cx.listener(move |app, _: &gpui_kit::ClickEvent, _window, cx| {
                cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(copy_hex.clone()));
                app.show_toast(
                    format!("{} {copy_hex}", String::from(t!("tools.options.copied"))),
                    crate::state::ToastSeverity::Info,
                    cx,
                );
            }),
        )
        .child(value_text(hex))
        .child(
            Icon::default()
                .data(icons::with_stroke(icons::COPY, 2.0))
                .size(px(ICON_SM))
                .text_color(ZINC),
        )
}

pub(super) fn tolerance_preset(
    id: &'static str,
    value: &'static str,
    active: bool,
    cx: &gpui_kit::Context<crate::app::App>,
    on_click: impl Fn(&mut crate::app::App, &mut gpui_kit::Context<crate::app::App>) + 'static,
) -> impl IntoElement {
    let chip = toolbar_field(id, Some(ui::HOVER_FILL))
        .test_support()
        .font_family(ui::FONT_MONO)
        .text_size(px(TEXT_XS))
        .bg(if active { ACCENT_20 } else { FIELD_40 })
        .text_color(if active { color::WHITE } else { ZINC })
        .font_weight(if active {
            FontWeight(700.)
        } else {
            FontWeight(500.)
        })
        .on_click(cx.listener(move |app, _: &gpui_kit::ClickEvent, _window, cx| on_click(app, cx)));

    if active {
        chip.shadow(vec![
            BoxShadow::new(px(0.), px(1.), SHADOW_XS).blur_radius(px(2.)),
        ])
    } else {
        chip
    }
    .child(value)
}

pub(super) fn tolerance_num_field(
    value: u32,
    editing: Option<String>,
    focus: Option<gpui_kit::FocusHandle>,
    cx: &gpui_kit::Context<crate::app::App>,
) -> impl IntoElement {
    let active = editing.is_some();
    let text = match editing {
        Some(buffer) if buffer.is_empty() => "|".to_string(),
        Some(buffer) => format!("{buffer}|"),
        None => value.to_string(),
    };
    let mut field = toolbar_field("opt-tolerance", Some(ui::HOVER_FILL))
        .test_support()
        .w(px(TOLERANCE_FIELD_W))
        .justify_end()
        .shadow(ui::outline_cue(active))
        .on_click(cx.listener(|app, _: &gpui_kit::ClickEvent, window, cx| {
            app.begin_fill_tolerance_field(window, cx);
        }))
        .child(
            div()
                .font_family(ui::FONT_MONO)
                .text_size(px(TEXT_SM))
                .font_weight(FontWeight(600.))
                .text_color(color::WHITE)
                .child(text),
        );
    if let Some(handle) = focus {
        field = ui::tabbable_focus(field, &handle).on_key_down(cx.listener(
            |app, event: &gpui_kit::KeyDownEvent, window, cx| {
                app.num_field_key_in_row(
                    "opt-tolerance",
                    event,
                    window,
                    move |app, window, cx| {
                        app.begin_fill_tolerance_field(window, cx);
                    },
                    cx,
                );
            },
        ));
    }
    field
}

pub(super) fn tolerance_slider(
    state: &gpui_kit::Entity<AppState>,
    cx: &Context<crate::app::App>,
) -> impl IntoElement {
    let (pct, bounds, capture, focus) = {
        let s = state.read(cx);
        (
            (s.fill_tolerance as f32 / 255.0) * 100.0,
            s.bounds.tolerance_slider.clone(),
            s.bounds.slider_capture.clone(),
            s.slider_focus_for(crate::state::SliderTarget::Tolerance),
        )
    };
    let visual = h_flex()
        .id("opt-tolerance-slider")
        .test_support()
        .relative()
        .flex_shrink_0()
        .w(px(TOLERANCE_SLIDER_W))
        .items_center()
        .child(ui::slider(pct, None, ui::SliderKind::Alpha, true));
    let visual = super::slider_surface::track_focus_and_keys(
        visual,
        &focus,
        crate::state::SliderTarget::Tolerance,
        cx,
    );
    super::slider_surface::BarSliderSurface::new(
        visual,
        cx.entity().downgrade(),
        crate::state::SliderTarget::Tolerance,
        bounds,
        capture,
        focus,
    )
}

/// The endpoint order matches the fill path: fade the foreground, then Reverse swaps.
pub(super) fn gradient_preview(
    fg: [u8; 4],
    bg: [u8; 4],
    fg_transparent: bool,
    reverse: bool,
) -> (Hsla, Hsla) {
    let fg = crate::palette::hsla(fg);
    let mut from = fg;
    let mut to = crate::palette::hsla(bg);
    if fg_transparent {
        to = Hsla { a: 0.0, ..fg };
    }
    if reverse {
        std::mem::swap(&mut from, &mut to);
    }
    (from, to)
}

pub(super) fn gradient_strip(from: Hsla, to: Hsla) -> Div {
    let mut shadows = vec![
        crate::components::ui::inset_well(),
        BoxShadow::new(px(0.), px(0.), color::WHITE_10).spread_radius(px(1.)),
    ];
    shadows.extend(shadow_sm_layers());
    div()
        .relative()
        .flex_shrink_0()
        .h(px(STRIP_H))
        .w(px(STRIP_W))
        .rounded(px(RADIUS))
        .border_1()
        .border_color(color::BORDER)
        .overflow_hidden()
        .bg(STRIP_BG)
        .shadow(shadows)
        .child(
            div()
                .absolute()
                .inset(px(0.))
                .bg(checkerboard(STRIP_CHECK, 8.)),
        )
        .child(div().absolute().inset(px(0.)).bg(linear_gradient(
            90.0,
            linear_color_stop(from, 0.0),
            linear_color_stop(to, 1.0),
        )))
}

pub(super) fn round_swatch(fill: Hsla) -> Div {
    let mut shadows = vec![ring_white_20()];
    shadows.extend(shadow_sm_layers());
    div()
        .size(px(ICON_MD))
        .flex_shrink_0()
        .rounded_full()
        .border_1()
        .border_color(color::BORDER)
        .bg(fill)
        .shadow(shadows)
}

pub(super) fn reverse_button(
    active: bool,
    cx: &gpui_kit::Context<crate::app::App>,
) -> impl IntoElement {
    div()
        .id("opt-reverse")
        .test_support()
        .on_click(cx.listener(|app, _: &gpui_kit::ClickEvent, _window, cx| {
            app.toggle_tool_flag(ToolFlag::GradientReverse, cx);
        }))
        .h(px(CTRL_H))
        .flex_shrink_0()
        .h_flex()
        .items_center()
        .gap(px(GAP))
        .rounded(px(RADIUS))
        .border_1()
        .border_color(if active { color::ACCENT } else { color::BORDER })
        .bg(if active { ACCENT_20 } else { FIELD_40 })
        .px(px(PILL_PX))
        .text_size(px(TEXT_SM))
        .font_weight(FontWeight(600.))
        .text_color(if active { color::WHITE } else { ZINC })
        .child(div().text_size(px(TEXT_MD)).child("\u{21c4}")) // i18n-exempt: glyph or symbol
        .child(div().child(String::from(t!("tools.options.reverse"))))
}

pub(super) fn fill_swatch(color_value: [u8; 4], cx: &Context<crate::app::App>) -> impl IntoElement {
    div()
        .id("opt-fill-color")
        .test_support()
        .size(px(SWATCH_FILL))
        .flex_shrink_0()
        .rounded(px(RADIUS_SM))
        .border_1()
        .border_color(color::BORDER)
        .bg(crate::palette::hsla(color_value))
        .shadow(vec![ring_white_20()])
        .on_click(cx.listener(|app, _: &gpui_kit::ClickEvent, window, cx| {
            app.open_color_picker(crate::state::ColorTarget::ShapeFill, window, cx);
        }))
}

pub(super) fn shape_arrow_toggle(enabled: bool, cx: &Context<crate::app::App>) -> impl IntoElement {
    div()
        .id("opt-shape-arrow")
        .test_support()
        .h(px(CTRL_H))
        .flex_shrink_0()
        .h_flex()
        .items_center()
        .rounded(px(RADIUS))
        .border_1()
        .border_color(color::BORDER)
        .bg(if enabled { ACCENT_20 } else { color::FIELD })
        .px(px(PILL_PX))
        .text_size(px(TEXT_SM))
        .font_weight(if enabled {
            FontWeight(600.)
        } else {
            FontWeight(500.)
        })
        .text_color(if enabled { color::WHITE } else { ZINC })
        .on_click(cx.listener(|app, _: &gpui_kit::ClickEvent, _window, cx| {
            app.toggle_tool_flag(crate::app::tool_settings::ToolFlag::ShapeArrowHead, cx);
        }))
        .child(String::from(t!("tools.options.shapes.arrow")))
}

/// Inline corner-radius edit: valid keystrokes commit live, Enter ends, Escape restores.
pub(super) fn radius_field(
    radius: f64,
    editing: Option<String>,
    focus: Option<gpui_kit::FocusHandle>,
    cx: &Context<crate::app::App>,
) -> impl IntoElement {
    let active = editing.is_some();
    let text = match editing {
        Some(buffer) if buffer.is_empty() => "|".to_string(),
        Some(buffer) => format!("{buffer}|"),
        None => format!("{radius:.0}"),
    };
    let mut field = h_flex()
        .id("opt-shape-radius")
        .test_support()
        .h(px(CTRL_H))
        .flex_shrink_0()
        .items_center()
        .gap(px(ITEM_GAP))
        .rounded(px(RADIUS))
        .border_1()
        .border_color(color::BORDER)
        .shadow(ui::ring_cue(active))
        .bg(color::FIELD)
        .px(px(FIELD_PX))
        .on_click(cx.listener(|app, _: &gpui_kit::ClickEvent, window, cx| {
            app.begin_shape_radius_field(window, cx);
        }))
        .child(dim_span(&String::from(t!("properties.cornerRadius"))))
        .child(
            div()
                .w(px(RADIUS_INPUT_W))
                .flex_none()
                .text_center()
                .font_family(ui::FONT_MONO)
                .text_size(px(TEXT_SM))
                .font_weight(FontWeight(600.))
                .text_color(color::WHITE)
                .child(text),
        )
        .child(dim_span("px")); // i18n-exempt: technical token (unit)
    if let Some(handle) = focus {
        field = ui::tabbable_focus(field, &handle).on_key_down(cx.listener(
            |app, event: &gpui_kit::KeyDownEvent, window, cx| {
                app.num_field_key_in_row(
                    "opt-shape-radius",
                    event,
                    window,
                    move |app, window, cx| {
                        app.begin_shape_radius_field(window, cx);
                    },
                    cx,
                );
            },
        ));
    }
    field
}

/// Enabled only while a pixel selection is committed; a commit rewrites one dimension through core history.
#[allow(clippy::too_many_arguments)]
pub(super) fn selection_field(
    id: &'static str,
    label: &str,
    width: f32,
    value: String,
    suffix: &'static str,
    editing: Option<String>,
    focus: Option<gpui_kit::FocusHandle>,
    cx: &Context<crate::app::App>,
) -> impl IntoElement {
    numeric_field(
        id,
        label,
        width,
        value,
        suffix,
        editing,
        focus,
        crate::app::App::begin_selection_field,
        cx,
    )
}

#[allow(clippy::too_many_arguments)] // the field box, its value and its edit session stay positional
pub(super) fn transform_field(
    id: &'static str,
    label: &str,
    width: f32,
    value: String,
    suffix: &'static str,
    editing: Option<String>,
    focus: Option<gpui_kit::FocusHandle>,
    cx: &Context<crate::app::App>,
) -> impl IntoElement {
    numeric_field(
        id,
        label,
        width,
        value,
        suffix,
        editing,
        focus,
        crate::app::App::begin_transform_field,
        cx,
    )
}

#[allow(clippy::too_many_arguments)] // geometry, value, session and opener of one box
pub(super) fn numeric_field(
    id: &'static str,
    label: &str,
    width: f32,
    value: String,
    suffix: &'static str,
    editing: Option<String>,
    focus: Option<gpui_kit::FocusHandle>,
    open: fn(
        &mut crate::app::App,
        &'static str,
        &mut gpui_kit::Window,
        &mut gpui_kit::Context<crate::app::App>,
    ),
    cx: &Context<crate::app::App>,
) -> impl IntoElement {
    let active = editing.is_some();
    let text = match editing {
        Some(buffer) if buffer.is_empty() => "|".to_string(),
        Some(buffer) => format!("{buffer}|"),
        None => value,
    };
    let mut field = toolbar_field(id, Some(ui::HOVER_FILL))
        .test_support()
        .w(px(width))
        .flex_shrink_0()
        .gap(px(ITEM_GAP))
        .shadow(ui::ring_cue(active))
        .overflow_hidden()
        .on_click(
            cx.listener(move |app, _: &gpui_kit::ClickEvent, window, cx| {
                open(app, id, window, cx);
            }),
        )
        .child(dim_span(label))
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .overflow_hidden()
                .whitespace_nowrap()
                .font_family(ui::FONT_MONO)
                .text_size(px(TEXT_SM))
                .font_weight(FontWeight(600.))
                .text_color(color::WHITE)
                .child(text),
        )
        .child(dim_span(suffix));
    if let Some(handle) = focus {
        field = ui::tabbable_focus(field, &handle).on_key_down(cx.listener(
            move |app, event: &gpui_kit::KeyDownEvent, window, cx| {
                app.num_field_key_in_row(
                    id,
                    event,
                    window,
                    move |app, window, cx| {
                        open(app, id, window, cx);
                    },
                    cx,
                );
            },
        ));
    }
    field
}

pub(super) fn caps_label(text: &str) -> Div {
    div()
        .mr(px(MR_LABEL))
        .text_size(px(TEXT_XS))
        .font_weight(FontWeight(700.))
        .text_color(color::TEXT_DIM)
        .child(text.to_string())
}

/// 22x18 flat swatch, not the circular [`round_swatch`]: live BG, dimmed while off, opens the picker.
pub(super) fn crop_fill_swatch_group(
    fill_checked: bool,
    bg: [u8; 4],
    cx: &Context<crate::app::App>,
) -> impl IntoElement {
    let mut group = toolbar_field("opt-crop-use-bg", fill_checked.then_some(ui::HOVER_FILL))
        .test_support()
        .gap(px(ITEM_GAP))
        .rounded(px(RADIUS_SM))
        .child(
            div()
                .h(px(18.0))
                .w(px(22.0))
                .flex_shrink_0()
                .rounded(px(RADIUS_SM))
                .border_1()
                .border_color(color::BORDER)
                .bg(crate::palette::hsla(bg)),
        )
        .child(
            div()
                .flex_shrink_0()
                .text_size(px(TEXT_XS))
                .text_color(ZINC)
                .font_weight(FontWeight(500.))
                .child("Use BG"), // i18n-exempt: not in catalog
        );
    if fill_checked {
        group = group
            .tab_index(0)
            .on_key_down(
                cx.listener(|app, event: &gpui_kit::KeyDownEvent, window, cx| {
                    if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                        app.open_color_picker(crate::state::ColorTarget::Background, window, cx);
                    }
                }),
            )
            .on_click(cx.listener(|app, _: &gpui_kit::ClickEvent, window, cx| {
                app.open_color_picker(crate::state::ColorTarget::Background, window, cx);
            }));
    } else {
        group = group.opacity(0.35);
    }
    group
}

/// ACCENT_15 is the measured Crop-bar blend, `#3a2b20` over `#1b1b1b`; no measurement covers the transform bar.
pub(super) fn apply_button(cx: &gpui_kit::Context<crate::app::App>) -> impl IntoElement {
    bar_action_button(
        "opt-apply",
        String::from(t!("common.apply")),
        BarActionTone::Primary,
    )
    .test_support()
    .on_click(cx.listener(|app, _: &gpui_kit::ClickEvent, _window, cx| {
        let result = app.apply_crop(cx);
        match result {
            Ok(()) => app.set_status_error(None, cx),
            Err(error) => app.set_status_error(Some(format!("Crop: {error}")), cx),
        }
    }))
}

/// Border-only ghost: the interior stays the bar's `#1b1b1b` (27), not the field's 37; only the border and `#A1A1AA` label paint.
pub(super) fn cancel_button(cx: &gpui_kit::Context<crate::app::App>) -> impl IntoElement {
    bar_action_button(
        "opt-cancel",
        String::from(t!("common.cancel")),
        BarActionTone::Secondary,
    )
    .test_support()
    .on_click(cx.listener(|app, _: &gpui_kit::ClickEvent, _window, cx| {
        app.cancel_crop(cx);
    }))
}
