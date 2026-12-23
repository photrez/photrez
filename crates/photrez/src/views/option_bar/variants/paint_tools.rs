//! The Eyedropper, Paint Bucket and Gradient bars.
use rust_i18n::t;

use super::*;

/// The `Eyedropper` variant.
pub(super) fn eyedropper_items(
    state: &gpui_kit::Entity<AppState>,
    row: Div,
    cx: &Context<crate::app::App>,
    _more: &mut Option<Div>,
) -> Div {
    let (auto_copy, fg_color) = {
        let s = state.read(cx);
        (s.auto_copy_hex, s.fg_color)
    };
    row.child(tool_pill(
        icons::with_stroke(icons::PIPETTE, STROKE_PILL),
        String::from(t!(PILL_LABEL_EYEDROPPER_KEY)),
    ))
    .child(divider())
    .child(
        h_flex()
            .flex_shrink_0()
            .items_center()
            .gap(px(GAP))
            .child(fg_swatch_square(fg_color))
            .child(tooltip(
                state,
                "opt-copy-hex",
                String::from(t!("tools.options.clickToCopyHex")),
                None,
                cx,
                hex_badge(fg_color, cx),
            )),
    )
    .child(divider())
    .child(option_checkbox_action(
        "opt-auto-copy",
        String::from(t!("tools.options.autoCopyHex")),
        auto_copy,
        None,
        cx,
        |app, cx| app.toggle_tool_flag(ToolFlag::AutoCopyHex, cx),
    ))
}

// ── Paint Bucket ───────────────────────────────────────────────────────────────

/// The `PaintBucket` variant.
pub(super) fn paint_bucket_items(
    state: &gpui_kit::Entity<AppState>,
    row: Div,
    cx: &Context<crate::app::App>,
    more: &mut Option<Div>,
) -> Div {
    let (tolerance, contiguous, editing, focus) = {
        let s = state.read(cx);
        (
            s.fill_tolerance,
            s.fill_contiguous,
            s.num_field
                .as_ref()
                .filter(|field| field.id == "opt-tolerance")
                .map(|field| field.buffer.clone()),
            s.num_field_focus_for("opt-tolerance"),
        )
    };
    // Below its budget the quick presets fold into More instead of clipping.
    let overflow = !bar_fits(PAINT_PRESETS_MIN);
    let presets = || {
        h_flex()
            .flex_shrink_0()
            .items_center()
            .gap(px(ITEM_GAP))
            .children(
                TOLERANCE_IDS
                    .into_iter()
                    .zip(TOLERANCE_PRESETS)
                    .map(|(id, value)| {
                        let active = value
                            .parse::<u32>()
                            .map(|preset| preset == tolerance)
                            .unwrap_or(false);
                        tolerance_preset(id, value, active, cx, move |app, cx| {
                            if let Ok(preset) = value.parse::<f64>() {
                                let _ = app.set_fill_tolerance(preset, cx);
                            }
                        })
                    }),
            )
    };
    let contiguous_label = String::from(t!("tools.options.contiguous"));
    let contiguous = option_checkbox_action(
        "opt-contiguous",
        contiguous_label,
        contiguous,
        None,
        cx,
        |app, cx| app.toggle_tool_flag(ToolFlag::FillContiguous, cx),
    );
    let mut group = h_flex()
        .flex_shrink_0()
        .items_center()
        .gap(px(GAP))
        .child(tool_pill(
            icons::with_stroke(icons::PAINT_BUCKET, STROKE_PILL),
            String::from(t!("tools.paintBucket")),
        ))
        .child(divider())
        .child(
            h_flex()
                .flex_shrink_0()
                .items_center()
                .gap(px(GAP))
                .child(dim_span(&format!(
                    "{}:",
                    String::from(t!("tools.options.tolerance"))
                )))
                .child(tolerance_slider(state, cx))
                .child(tolerance_num_field(tolerance, editing, focus, cx)),
        );
    if overflow {
        *more = Some(paint_more_dropdown(state, tolerance, presets(), cx));
        group = group.child(divider()).child(contiguous);
    } else {
        group = group.child(presets()).child(divider()).child(contiguous);
    }
    row.child(group)
}

/// Narrow-bar overflow for the paint bucket: the tolerance quick presets.
fn paint_more_dropdown(
    state: &gpui_kit::Entity<AppState>,
    tolerance: u32,
    presets: impl IntoElement,
    cx: &Context<crate::app::App>,
) -> Div {
    let open = state.read(cx).more_open;
    let body = gpui_kit::base::v_flex()
        .gap(px(GAP))
        .child(overflow_caption(&String::from(t!(
            "tools.options.tolerance"
        ))))
        .child(overflow_group_row().w_full().child(presets));
    more_dropdown_overflow(
        open,
        tolerance != 0,
        204.0,
        MoreSurface::Inspector,
        state,
        cx,
        body,
    )
}

// ── Gradient ───────────────────────────────────────────────────────────────────

/// The `Gradient` variant.
pub(super) fn gradient_items(
    state: &gpui_kit::Entity<AppState>,
    row: Div,
    cx: &Context<crate::app::App>,
    more: &mut Option<Div>,
) -> Div {
    let (fg_color, bg_color, radial, fg_transparent, reverse, open, cursor) = {
        let s = state.read(cx);
        (
            s.fg_color,
            s.bg_color,
            s.gradient_radial,
            s.gradient_fg_transparent,
            s.gradient_reverse,
            s.open_select,
            s.select_cursor,
        )
    };
    let (from, to) = gradient_preview(fg_color, bg_color, fg_transparent, reverse);
    let (gradient_type_options, gradient_preset_options) =
        super::shape::gradient_option_labels(crate::i18n::locale());
    let preset_active = if open == Some("opt-gradient-preset") {
        cursor
    } else if fg_transparent {
        1
    } else {
        0
    };
    let type_active = if open == Some("opt-gradient-type") {
        cursor
    } else {
        usize::from(radial)
    };
    // Below its budget the preset list and Reverse fold into More.
    let overflow = !bar_fits(GRADIENT_SECONDARY_MIN);
    let preset_select = || {
        live_select(
            "opt-gradient-preset",
            None,
            Some(format!("{}: ", String::from(t!("tools.options.gradientPreset"))).as_str()),
            if fg_transparent {
                String::from(t!("tools.options.fgTransparent"))
            } else {
                String::from(t!(GRADIENT_PRESET_KEY))
            },
            gradient_preset_options,
            preset_active,
            open == Some("opt-gradient-preset"),
            state.read(cx).bounds.select_panel.clone(),
            cx,
        )
        .into_any_element()
    };
    let reverse_toggle = || reverse_button(reverse, cx).into_any_element();
    let mut group = h_flex()
        .flex_shrink_0()
        .items_center()
        .gap(px(GAP))
        .child(tool_pill(
            icons::with_stroke(icons::SWATCH, STROKE_PILL),
            String::from(t!(PILL_LABEL_GRADIENT_KEY)),
        ))
        .child(divider())
        .child(live_select(
            "opt-gradient-type",
            None,
            None,
            gradient_type_options
                .get(usize::from(radial))
                .copied()
                .unwrap_or_default()
                .to_string(),
            gradient_type_options,
            type_active,
            open == Some("opt-gradient-type"),
            state.read(cx).bounds.select_panel.clone(),
            cx,
        ))
        .child(divider())
        .child({
            let (from_target, to_target) = gradient_stop_targets(fg_transparent, reverse);
            h_flex()
                .flex_shrink_0()
                .items_center()
                .gap(px(GAP))
                .child(clickable_swatch("opt-gradient-from", from, from_target, cx))
                .child(
                    div()
                        .id("opt-gradient-strip")
                        .test_support()
                        .on_click(cx.listener(|app, _: &gpui_kit::ClickEvent, window, cx| {
                            app.open_color_picker(
                                crate::state::ColorTarget::Foreground,
                                window,
                                cx,
                            );
                        }))
                        .child(gradient_strip(from, to)),
                )
                .child(clickable_swatch("opt-gradient-to", to, to_target, cx))
        });
    if overflow {
        *more = Some(gradient_more_dropdown(
            state,
            reverse || fg_transparent,
            preset_select(),
            reverse_toggle(),
            cx,
        ));
    } else {
        group = group
            .child(divider())
            .child(preset_select())
            .child(divider())
            .child(reverse_toggle());
    }
    row.child(group)
}

/// Which channel each displayed stop edits, following Reverse and the preset.
pub(super) fn gradient_stop_targets(
    fg_transparent: bool,
    reverse: bool,
) -> (crate::state::ColorTarget, crate::state::ColorTarget) {
    use crate::state::ColorTarget;
    // FG-to-transparent paints the foreground at both ends; Reverse swaps the display.
    let (mut from, mut to) = if fg_transparent {
        (ColorTarget::Foreground, ColorTarget::Foreground)
    } else {
        (ColorTarget::Foreground, ColorTarget::Background)
    };
    if reverse {
        std::mem::swap(&mut from, &mut to);
    }
    (from, to)
}

/// A round gradient stop that opens the color picker for its channel.
pub(super) fn clickable_swatch(
    id: &'static str,
    fill: Hsla,
    target: crate::state::ColorTarget,
    cx: &Context<crate::app::App>,
) -> impl IntoElement {
    round_swatch(fill)
        .id(id)
        .test_support()
        .on_click(
            cx.listener(move |app, _: &gpui_kit::ClickEvent, window, cx| {
                app.open_color_picker(target, window, cx);
            }),
        )
}

/// Narrow-bar overflow for the gradient: its preset list and Reverse toggle.
fn gradient_more_dropdown(
    state: &gpui_kit::Entity<AppState>,
    hidden_active: bool,
    preset_select: gpui_kit::AnyElement,
    reverse_toggle: gpui_kit::AnyElement,
    cx: &Context<crate::app::App>,
) -> Div {
    let open = state.read(cx).more_open;
    let body = gpui_kit::base::v_flex()
        .gap(px(GAP))
        .child(preset_select)
        .child(reverse_toggle);
    more_dropdown_overflow(
        open,
        hidden_active,
        224.0,
        MoreSurface::Inspector,
        state,
        cx,
        body,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::ColorTarget;

    #[test]
    fn gradient_stop_targets_follow_reverse_and_the_transparent_preset() {
        assert_eq!(
            gradient_stop_targets(false, false),
            (ColorTarget::Foreground, ColorTarget::Background)
        );
        assert_eq!(
            gradient_stop_targets(false, true),
            (ColorTarget::Background, ColorTarget::Foreground),
            "Reverse swaps the displayed stops"
        );
        assert_eq!(
            gradient_stop_targets(true, false),
            (ColorTarget::Foreground, ColorTarget::Foreground),
            "the transparent preset paints the foreground at both ends"
        );
        assert_eq!(
            gradient_stop_targets(true, true),
            (ColorTarget::Foreground, ColorTarget::Foreground)
        );
    }
}
