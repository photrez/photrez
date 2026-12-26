use rust_i18n::t;

use super::*;

pub(super) const BRUSH_PRESET_LABELS: [&str; 4] =
    ["Hard Round", "Soft Round", "Detail", "Large Soft"]; // i18n-exempt: not in catalog
pub(super) const ERASER_PRESET_LABELS: [&str; 6] = [
    "Hard Round",
    "Soft Round",
    "Detail",
    "Large Soft",
    "Hard Eraser",
    "Soft Eraser",
]; // i18n-exempt: not in catalog

pub(super) fn brush_items(
    state: &gpui_kit::Entity<AppState>,
    row: Div,
    eraser: bool,
    cx: &Context<crate::app::App>,
    more: &mut Option<Div>,
) -> Div {
    let (size, hardness, opacity, flow, smoothing, preset, open, cursor) = {
        let s = state.read(cx);
        if eraser {
            (
                s.eraser.size,
                s.eraser.hardness,
                s.eraser.opacity,
                s.eraser.flow,
                s.eraser.smoothing,
                s.eraser_preset_index,
                s.open_select,
                s.select_cursor,
            )
        } else {
            (
                s.brush.size,
                s.brush.hardness,
                s.brush.opacity,
                s.brush.flow,
                s.brush.smoothing,
                s.brush_preset_index,
                s.open_select,
                s.select_cursor,
            )
        }
    };
    let labels: &'static [&'static str] = if eraser {
        &ERASER_PRESET_LABELS
    } else {
        &BRUSH_PRESET_LABELS
    };
    let preset_active = if preset < labels.len() {
        preset
    } else {
        usize::MAX
    };
    let preset_name = labels.get(preset).copied().unwrap_or("Custom"); // i18n-exempt: not in catalog
    let editing = |id: &'static str| editing_value(state.read(cx).num_field.as_ref(), id);
    let focus = |id: &'static str| state.read(cx).num_field_focus_for(id);
    let p = brush_params(eraser);
    let row = row
        .child(tool_pill(
            icons::with_stroke(p.icon, STROKE_PILL),
            String::from(t!(p.label)),
        ))
        .child(divider())
        .child(brush_field(
            FieldLook {
                id: "opt-brush-size",
                label: String::from(t!("tools.options.size")),
                width: PAINT_INPUT_W,
                suffix: "px",
            },
            format!("{size:.0}"),
            editing("opt-brush-size"),
            focus("opt-brush-size"),
            cx,
        ))
        .when(
            bar_fits(if eraser {
                ERASER_SLIDER_MIN
            } else {
                BRUSH_SLIDER_MIN
            }),
            |el| {
                let percent = crate::app::brush_menu::paint_size_to_slider(size) as f32;
                el.child(brush_size_slider(percent, state, cx))
            },
        )
        .child(divider())
        .child(brush_field(
            FieldLook {
                id: "opt-brush-hardness",
                label: String::from(t!("tools.options.hard")),
                width: PAINT_INPUT_W_SM,
                suffix: "%",
            },
            format!("{:.0}", hardness * 100.0),
            editing("opt-brush-hardness"),
            focus("opt-brush-hardness"),
            cx,
        ))
        .child(brush_field(
            FieldLook {
                id: "opt-brush-opacity",
                label: String::from(t!("tools.options.strength")),
                width: PAINT_INPUT_W_SM,
                suffix: "%",
            },
            format!("{:.0}", opacity * 100.0),
            editing("opt-brush-opacity"),
            focus("opt-brush-opacity"),
            cx,
        ))
        .when(
            bar_fits(if eraser {
                ERASER_SECONDARY_MIN
            } else {
                BRUSH_SECONDARY_MIN
            }),
            |el| {
                el.child(brush_field(
                    FieldLook {
                        id: "opt-brush-flow",
                        label: String::from(t!("tools.options.flow")),
                        width: PAINT_INPUT_W_SM,
                        suffix: "%",
                    },
                    format!("{:.0}", flow * 100.0),
                    editing("opt-brush-flow"),
                    focus("opt-brush-flow"),
                    cx,
                ))
                .child(brush_field(
                    FieldLook {
                        id: "opt-brush-smoothing",
                        label: String::from(t!("tools.options.smooth")),
                        width: PAINT_INPUT_W_SM,
                        suffix: "%",
                    },
                    format!("{smoothing:.0}"),
                    editing("opt-brush-smoothing"),
                    focus("opt-brush-smoothing"),
                    cx,
                ))
                .child(tooltip(
                    state,
                    "opt-brush-preset",
                    String::from(t!("tools.options.brushPresets")),
                    None,
                    cx,
                    live_select(
                        "opt-brush-preset",
                        None,
                        None,
                        preset_name.to_string(),
                        labels,
                        if open == Some("opt-brush-preset") {
                            cursor
                        } else {
                            preset_active
                        },
                        open == Some("opt-brush-preset"),
                        state.read(cx).bounds.select_panel.clone(),
                        cx,
                    ),
                ))
                .when(eraser, |el| {
                    el.child(hard100_button("opt-brush-hard100", "Hard 100", cx)) // i18n-exempt: fixed control label, not in catalog
                })
            },
        );
    if !bar_fits(if eraser {
        ERASER_SECONDARY_MIN
    } else {
        BRUSH_SECONDARY_MIN
    }) {
        *more = Some(brush_more_dropdown(
            state,
            eraser,
            flow,
            smoothing,
            labels,
            preset_active,
            cx,
        ));
    }
    row
}

/// Narrow-bar overflow: Flow, Smoothing, a direct preset grid and the eraser helper.
#[allow(clippy::too_many_arguments)]
pub(super) fn brush_more_dropdown(
    state: &gpui_kit::Entity<AppState>,
    eraser: bool,
    flow: f64,
    smoothing: f64,
    labels: &'static [&'static str],
    preset_active: usize,
    cx: &Context<crate::app::App>,
) -> Div {
    let open = state.read(cx).more_open;
    let editing = |id: &'static str| editing_value(state.read(cx).num_field.as_ref(), id);
    let mut body = gpui_kit::base::v_flex()
        .gap(px(GAP))
        .child(inspector_field_row(
            String::from(t!("tools.options.flow")),
            numeric_field(
                "opt-brush-flow",
                String::new(),
                FieldWidth::Value(PAINT_INPUT_W_SM),
                format!("{:.0}", flow * 100.0),
                "%",
                editing("opt-brush-flow"),
                state.read(cx).num_field_focus_for("opt-brush-flow"),
                crate::app::App::begin_brush_field,
                cx,
            ),
        ))
        .child(inspector_field_row(
            String::from(t!("tools.options.smoothing")),
            numeric_field(
                "opt-brush-smoothing",
                String::new(),
                FieldWidth::Value(PAINT_INPUT_W_SM),
                format!("{smoothing:.0}"),
                "%",
                editing("opt-brush-smoothing"),
                state.read(cx).num_field_focus_for("opt-brush-smoothing"),
                crate::app::App::begin_brush_field,
                cx,
            ),
        ))
        .child(overflow_divider())
        .child(tooltip_overflow(
            state,
            "opt-brush-preset",
            String::from(t!("tools.options.brushPresets")),
            None,
            cx,
            preset_grid(labels, preset_active, cx),
        ));
    if eraser {
        body = body.child(hard100_button(
            "opt-more-hard100",
            "Reset to Hard 100%", // i18n-exempt: fixed control label, not in catalog
            cx,
        ));
    }
    more_dropdown_overflow(
        open,
        preset_active != usize::MAX || flow != 1.0 || smoothing != 0.0,
        236.0,
        MoreSurface::Inspector,
        state,
        cx,
        body,
    )
}

/// A 2-column grid of direct preset buttons.
fn preset_grid(
    labels: &'static [&'static str],
    active: usize,
    cx: &Context<crate::app::App>,
) -> impl IntoElement {
    let mut rows = gpui_kit::base::v_flex()
        .id("opt-brush-preset")
        .test_support()
        .gap(px(ITEM_GAP));
    let mut index = 0;
    for pair in labels.chunks(2) {
        let mut row = h_flex().gap(px(ITEM_GAP));
        for label in pair {
            let i = index;
            row = row.child(
                div()
                    .id(format!("opt-brush-preset-{i}"))
                    .test_support()
                    .flex_1()
                    .min_w(px(0.0))
                    .h(px(24.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(RADIUS_SM))
                    .border_1()
                    .text_size(px(TEXT_XS))
                    .font_weight(FontWeight(600.))
                    .text_color(if i == active {
                        color::ACCENT
                    } else {
                        color::TEXT_DIM
                    })
                    .when(i == active, |el| {
                        el.bg(color::ACCENT_15)
                            .border_color(color::ACCENT.opacity(0.45))
                    })
                    .when(i != active, |el| {
                        el.border_color(color::BORDER).bg(color::FIELD)
                    })
                    .hover(|el| el.bg(ui::HOVER_FILL))
                    .on_click(
                        cx.listener(move |app, _: &gpui_kit::ClickEvent, _window, cx| {
                            app.apply_brush_preset(i, cx);
                        }),
                    )
                    .child(*label),
            );
            index += 1;
        }
        rows = rows.child(row);
    }
    rows
}
