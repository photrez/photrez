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
                .map(|field| field.edit.clone()),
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
                .map(|field| field.edit.clone()),
            s.bounds.text_stroke_panel.clone(),
            s.bounds.text_stroke_slider.clone(),
            s.bounds.slider_capture.clone(),
            s.slider_focus_for(crate::state::SliderTarget::TextStrokeWidth),
        )
    };
    // Stroke is Tier 1 from 580px; Box and S/TT fold only when their budget fails.
    let stroke_control = || -> gpui_kit::AnyElement {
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
        .into_any_element()
    };
    let box_control = |full_width: bool| -> gpui_kit::AnyElement {
        tooltip(
            state,
            "opt-box-mode",
            String::from(t!("tools.options.boxModeDesc")),
            None,
            cx,
            box_mode_control(state, full_width, cx),
        )
        .into_any_element()
    };
    let style_toggle = |id: &'static str, label: String, glyph: Div, active: bool| {
        tooltip(
            state,
            id,
            label,
            None,
            cx,
            text_toggle_action(id, glyph, active, cx, move |app, cx| {
                let _ = if id == "opt-strikethrough" {
                    app.toggle_text_strikethrough(cx)
                } else {
                    app.toggle_text_uppercase(cx)
                };
            }),
        )
        .into_any_element()
    };
    let strikethrough_toggle = || {
        style_toggle(
            "opt-strikethrough",
            String::from(t!("tools.options.strikethrough")),
            div()
                .line_through()
                .font_weight(FontWeight(700.))
                .text_size(px(TEXT_MD))
                .child("S"), // i18n-exempt: glyph or symbol
            strikethrough,
        )
    };
    let uppercase_toggle = || {
        style_toggle(
            "opt-uppercase",
            String::from(t!("tools.options.uppercase")),
            div()
                .font_weight(FontWeight(700.))
                .text_size(px(TEXT_XS))
                .child("TT"), // i18n-exempt: glyph or symbol
            uppercase,
        )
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
    let mut folded: Vec<gpui_kit::AnyElement> = Vec::new();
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
                    .font_family(crate::components::ui::FONT_UI)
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
        ))
        .child(divider())
        .child(align_group)
        .child(divider())
        .child(tooltip(
            state,
            "opt-text-color",
            String::from(t!("tools.options.textColor")),
            None,
            cx,
            text_color_swatch(state, cx),
        ));
    if bar_fits(TEXT_STROKE_MIN) {
        row = row.child(stroke_control());
    } else {
        folded.push(stroke_control());
    }
    if bar_fits(TEXT_BOX_MIN) {
        row = row.child(box_control(false));
    } else {
        folded.push(box_control(true));
    }
    if bar_fits(TEXT_STYLE_MIN) {
        row = row.child(strikethrough_toggle()).child(uppercase_toggle());
    } else {
        folded.push(text_style_row(strikethrough, uppercase, cx));
    }
    if !folded.is_empty() {
        let hidden_active = strikethrough || uppercase || stroke_width > 0.0;
        *more = Some(text_more_dropdown(state, hidden_active, folded, cx));
    }
    row
}

/// The folded style row: two equal labeled chips, never stacked squares.
fn text_style_row(
    strikethrough: bool,
    uppercase: bool,
    cx: &Context<crate::app::App>,
) -> gpui_kit::AnyElement {
    let chip = |id: &'static str,
                glyph: Div,
                label: String,
                active: bool,
                on_click: fn(&mut crate::app::App, &mut Context<crate::app::App>)| {
        div()
            .id(id)
            .test_support()
            .flex_1()
            .min_w(px(0.0))
            .h(px(CTRL_H))
            .h_flex()
            .items_center()
            .justify_center()
            .gap(px(ITEM_GAP))
            .rounded(px(RADIUS_SM))
            .border_1()
            .border_color(if active { color::ACCENT } else { color::BORDER })
            .bg(if active { ACCENT_20 } else { color::FIELD })
            .text_size(px(TEXT_XS))
            .font_weight(FontWeight(600.))
            .text_color(if active {
                color::ACCENT
            } else {
                color::TEXT_DIM
            })
            .hover(|el| el.bg(ui::HOVER_FILL))
            .on_click(
                cx.listener(move |app, _: &gpui_kit::ClickEvent, _window, cx| on_click(app, cx)),
            )
            .child(glyph)
            .child(label)
            .into_any_element()
    };
    h_flex()
        .w_full()
        .gap(px(ITEM_GAP))
        .child(chip(
            "opt-strikethrough",
            div()
                .line_through()
                .font_weight(FontWeight(700.))
                .child("S"), // i18n-exempt: glyph or symbol
            String::from(t!("tools.options.strikethrough")),
            strikethrough,
            |app, cx| {
                let _ = app.toggle_text_strikethrough(cx);
            },
        ))
        .child(chip(
            "opt-uppercase",
            div().font_weight(FontWeight(700.)).child("TT"), // i18n-exempt: glyph or symbol
            String::from(t!("tools.options.uppercase")),
            uppercase,
            |app, cx| {
                let _ = app.toggle_text_uppercase(cx);
            },
        ))
        .into_any_element()
}

/// Narrow-bar overflow for the text bar: style toggles, Box and Stroke.
fn text_more_dropdown(
    state: &gpui_kit::Entity<AppState>,
    hidden_active: bool,
    controls: Vec<gpui_kit::AnyElement>,
    cx: &Context<crate::app::App>,
) -> Div {
    let open = state.read(cx).more_open;
    let body = gpui_kit::base::v_flex().gap(px(GAP)).children(controls);
    more_dropdown_overflow(
        open,
        hidden_active,
        220.0,
        MoreSurface::Inspector,
        state,
        cx,
        body,
    )
}
