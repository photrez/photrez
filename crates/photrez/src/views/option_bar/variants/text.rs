//! The Text bar: weight labels and the option controls that reach the text layer.
use rust_i18n::t;

use super::*;
use crate::app::tool_settings::{TEXT_WEIGHT_LABELS, text_weight_index};

pub(super) fn text_items(
    state: &gpui_kit::Entity<AppState>,
    row: Div,
    cx: &Context<crate::app::App>,
    more: &mut Option<Div>,
) -> Div {
    let (
        _text_layer,
        size,
        editing,
        weight,
        italic,
        underline,
        strikethrough,
        uppercase,
        align,
        open,
        cursor,
        stroke_width,
        stroke_color,
        stroke_align,
        stroke_open,
        stroke_editing,
        stroke_panel_bounds,
        stroke_slider_bounds,
        stroke_capture,
        stroke_slider_focus,
    ) = {
        let s = state.read(cx);
        let text_layer = s.selected_layer_type.as_deref() == Some("text");
        (
            text_layer,
            if text_layer {
                s.selected_text_font_size
            } else {
                s.text_font_size
            },
            s.num_field
                .as_ref()
                .filter(|field| field.id == "opt-text-size")
                .map(|field| field.buffer.clone()),
            if text_layer {
                s.selected_text_font_weight
            } else {
                s.text_font_weight
            },
            if text_layer {
                s.selected_text_italic
            } else {
                s.text_italic
            },
            if text_layer {
                s.selected_text_underline
            } else {
                s.text_underline
            },
            if text_layer {
                s.selected_text_strikethrough
            } else {
                s.text_strikethrough
            },
            if text_layer {
                s.selected_text_uppercase
            } else {
                s.text_uppercase
            },
            if text_layer {
                s.selected_text_align
            } else {
                s.text_align
            },
            s.open_select,
            s.select_cursor,
            if text_layer {
                s.selected_text_stroke_width
            } else {
                s.text_stroke_width
            },
            if text_layer {
                s.selected_text_stroke_color.unwrap_or(s.text_stroke_color)
            } else {
                s.text_stroke_color
            },
            if text_layer {
                s.selected_text_stroke_align
            } else {
                s.text_stroke_align
            },
            s.text_stroke_popover_open,
            s.num_field
                .as_ref()
                .filter(|field| field.id == "opt-text-stroke-width")
                .map(|field| field.buffer.clone()),
            s.bounds.text_stroke_panel.clone(),
            s.bounds.text_stroke_slider.clone(),
            s.bounds.slider_capture.clone(),
            s.slider_focus_for(crate::state::SliderTarget::TextStrokeWidth),
        )
    };
    // Below 880px the style toggles, Box and Stroke fold into More.
    let overflow = !bar_fits(880.0);
    let secondary = || -> Vec<gpui_kit::AnyElement> {
        vec![
            tooltip(
                state,
                "opt-strikethrough",
                String::from(t!("tools.options.strikethrough")),
                None,
                cx,
                text_toggle_action(
                    "opt-strikethrough",
                    div()
                        .line_through()
                        .font_weight(FontWeight(700.))
                        .text_size(px(TEXT_MD))
                        .child("S"), // i18n-exempt: glyph or symbol
                    strikethrough,
                    cx,
                    |app, cx| {
                        let _ = app.toggle_text_strikethrough(cx);
                    },
                ),
            )
            .into_any_element(),
            tooltip(
                state,
                "opt-uppercase",
                String::from(t!("tools.options.uppercase")),
                None,
                cx,
                text_toggle_action(
                    "opt-uppercase",
                    div()
                        .font_weight(FontWeight(700.))
                        .text_size(px(TEXT_XS))
                        .child("TT"), // i18n-exempt: glyph or symbol
                    uppercase,
                    cx,
                    |app, cx| {
                        let _ = app.toggle_text_uppercase(cx);
                    },
                ),
            )
            .into_any_element(),
            tooltip(
                state,
                "opt-box-mode",
                String::from(t!("tools.options.boxModeDesc")),
                None,
                cx,
                box_mode_control(state, cx),
            )
            .into_any_element(),
            tooltip(
                state,
                "opt-text-stroke",
                String::from(t!("tools.options.strokeOptions")),
                None,
                cx,
                text_stroke_control(
                    stroke_width,
                    stroke_color,
                    stroke_align,
                    stroke_open,
                    stroke_editing,
                    state.read(cx).num_field_focus_for("opt-text-stroke-width"),
                    stroke_slider_focus,
                    stroke_panel_bounds,
                    stroke_slider_bounds,
                    stroke_capture,
                    cx,
                ),
            )
            .into_any_element(),
        ]
    };
    let align_group = bar_segmented(vec![
        tooltip(
            state,
            "opt-align-left",
            String::from(t!("properties.alignLeft")),
            None,
            cx,
            bar_segment(
                "opt-align-left",
                None,
                Some(icons::ALIGN_TEXT_LEFT),
                align == photrez_core::document::layer_params::TextAlign::Left,
                cx,
                |app, cx| {
                    let _ = app
                        .set_text_align(photrez_core::document::layer_params::TextAlign::Left, cx);
                },
            ),
        )
        .into_any_element(),
        tooltip(
            state,
            "opt-align-center",
            String::from(t!("properties.alignCenter")),
            None,
            cx,
            bar_segment(
                "opt-align-center",
                None,
                Some(icons::ALIGN_TEXT_CENTER),
                align == photrez_core::document::layer_params::TextAlign::Center,
                cx,
                |app, cx| {
                    let _ = app.set_text_align(
                        photrez_core::document::layer_params::TextAlign::Center,
                        cx,
                    );
                },
            ),
        )
        .into_any_element(),
        tooltip(
            state,
            "opt-align-right",
            String::from(t!("properties.alignRight")),
            None,
            cx,
            bar_segment(
                "opt-align-right",
                None,
                Some(icons::ALIGN_TEXT_RIGHT),
                align == photrez_core::document::layer_params::TextAlign::Right,
                cx,
                |app, cx| {
                    let _ = app
                        .set_text_align(photrez_core::document::layer_params::TextAlign::Right, cx);
                },
            ),
        )
        .into_any_element(),
    ]);
    let mut row = row
        .child(tool_pill(
            icons::with_stroke(icons::TYPE, STROKE_PILL),
            String::from(t!(PILL_LABEL_TEXT_KEY)),
        ))
        .child(divider())
        .child(font_family_button(state, cx))
        .child(divider())
        .child(font_size_field(
            size,
            editing,
            state.read(cx).num_field_focus_for("opt-text-size"),
            cx,
        ))
        .child(tooltip(
            state,
            "opt-weight",
            String::from(t!("tools.options.fontWeight")),
            None,
            cx,
            live_select(
                "opt-weight",
                None,
                None,
                TEXT_WEIGHT_LABELS[text_weight_index(weight)].to_string(),
                &TEXT_WEIGHT_LABELS,
                if open == Some("opt-weight") {
                    cursor
                } else {
                    text_weight_index(weight)
                },
                open == Some("opt-weight"),
                state.read(cx).bounds.select_panel.clone(),
                cx,
            ),
        ))
        .child(tooltip(
            state,
            "opt-italic",
            String::from(t!("tools.options.italic")),
            None,
            cx,
            text_toggle_action(
                "opt-italic",
                div()
                    .font_family("Georgia")
                    .italic()
                    .font_weight(FontWeight(700.))
                    .text_size(px(TEXT_MD))
                    .child("I"), // i18n-exempt: glyph or symbol
                italic,
                cx,
                |app, cx| {
                    let _ = app.toggle_text_italic(cx);
                },
            ),
        ))
        .child(tooltip(
            state,
            "opt-underline",
            String::from(t!("tools.options.underline")),
            None,
            cx,
            text_toggle_action(
                "opt-underline",
                div()
                    .underline()
                    .font_weight(FontWeight(700.))
                    .text_size(px(TEXT_MD))
                    .child("U"), // i18n-exempt: glyph or symbol
                underline,
                cx,
                |app, cx| {
                    let _ = app.toggle_text_underline(cx);
                },
            ),
        ));
    if overflow {
        *more = Some(text_more_dropdown(state, secondary(), cx));
    } else {
        for control in secondary() {
            row = row.child(control);
        }
    }
    row.child(divider())
        .child(align_group)
        .child(divider())
        .child(tooltip(
            state,
            "opt-text-color",
            String::from(t!("tools.options.textColor")),
            None,
            cx,
            text_color_swatch(state, cx),
        ))
}

/// Narrow-bar overflow for the text bar: style toggles, Box and Stroke.
fn text_more_dropdown(
    state: &gpui_kit::Entity<AppState>,
    controls: Vec<gpui_kit::AnyElement>,
    cx: &Context<crate::app::App>,
) -> Div {
    let open = state.read(cx).more_open;
    let body = gpui_kit::base::v_flex()
        .w(px(200.0))
        .gap(px(GAP))
        .children(controls);
    more_dropdown_overflow(open, state, cx, body)
}
