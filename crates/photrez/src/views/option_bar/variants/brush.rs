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
        .when(show_paint_size_slider(), |el| {
            let percent = crate::app::brush_menu::paint_size_to_slider(size) as f32;
            el.child(brush_size_slider(percent, state, cx))
        })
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
        .when(show_main_controls(), |el| {
            el.child(divider())
                .child(brush_field(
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
                    el.child(hard100_button("opt-brush-hard100", cx))
                })
        });
    if show_more_dropdown() {
        *more = Some(brush_more_dropdown(
            state,
            eraser,
            flow,
            smoothing,
            preset_name,
            labels,
            preset_active,
            cx,
        ));
    }
    row
}

/// Narrow-bar overflow: Flow, Smoothing, presets and the eraser helper, reachable below 880 px.
#[allow(clippy::too_many_arguments)]
pub(super) fn brush_more_dropdown(
    state: &gpui_kit::Entity<AppState>,
    eraser: bool,
    flow: f64,
    smoothing: f64,
    preset_name: &str,
    labels: &'static [&'static str],
    preset_active: usize,
    cx: &Context<crate::app::App>,
) -> Div {
    let (open, preset_open, cursor) = {
        let s = state.read(cx);
        (
            s.more_open,
            s.open_select == Some("opt-brush-preset"),
            s.select_cursor,
        )
    };
    let editing = |id: &'static str| editing_value(state.read(cx).num_field.as_ref(), id);
    let mut body = gpui_kit::base::v_flex()
        .w(px(200.0))
        .gap(px(GAP))
        .child(brush_field(
            FieldLook {
                id: "opt-brush-flow",
                label: String::from(t!("tools.options.flow")),
                width: PAINT_INPUT_W_SM,
                suffix: "%",
            },
            format!("{:.0}", flow * 100.0),
            editing("opt-brush-flow"),
            state.read(cx).num_field_focus_for("opt-brush-flow"),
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
            state.read(cx).num_field_focus_for("opt-brush-smoothing"),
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
                if preset_open { cursor } else { preset_active },
                preset_open,
                state.read(cx).bounds.select_panel.clone(),
                cx,
            ),
        ));
    if eraser {
        body = body.child(hard100_button("opt-more-hard100", cx));
    }
    more_dropdown_overflow(open, state, cx, body)
}
