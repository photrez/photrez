use super::*;
use rust_i18n::t;

/// The typography branch of the single-layer inspector: font, size/weight,
/// style/align, box mode, spacing and colour/stroke, in the panel's order.
/// Values come from the projected text layer;
/// the inline actions edit that layer through the same app handlers the option
/// bar uses.
pub(super) fn typography_section(
    state: &gpui_kit::Entity<crate::state::AppState>,
    cx: &Context<crate::app::App>,
) -> impl IntoElement {
    use photrez_core::document::layer_params::TextAlign;

    let (
        font_size,
        font_weight,
        italic,
        underline,
        align,
        line_height,
        letter_spacing,
        color,
        stroke_on,
        box_mode,
    ) = {
        let s = state.read(cx);
        (
            s.selected_text_font_size,
            s.selected_text_font_weight,
            s.selected_text_italic,
            s.selected_text_underline,
            s.selected_text_align,
            s.selected_text_line_height,
            s.selected_text_letter_spacing,
            s.selected_text_color.unwrap_or(s.fg_color),
            s.selected_text_stroke_width > 0.0,
            s.selected_text_box_mode.clone(),
        )
    };
    let (open, cursor, panel_bounds, num_session) = {
        let s = state.read(cx);
        (
            s.open_select,
            s.select_cursor,
            s.bounds.select_panel.clone(),
            s.num_field.clone(),
        )
    };
    let editing =
        |id: &'static str| crate::views::option_bar::editing_value(num_session.as_ref(), id);
    let focus_for = |id: &'static str| state.read(cx).num_field_focus_for(id);
    let area_active = box_mode == photrez_core::document::layer_params::TextBoxMode::Area;
    let locked = {
        let s = state.read(cx);
        s.layers
            .iter()
            .position(|row| row.id == s.selected_layer)
            .and_then(|index| s.layer_flags.get(index))
            .is_some_and(|flags| flags.locked)
    };
    let weight_index = crate::app::tool_settings::text_weight_index(font_weight);
    let align_button = |id: &'static str,
                        icon: &'static [u8],
                        target: TextAlign,
                        active: bool,
                        cx: &Context<crate::app::App>| {
        div()
            .id(id)
            .test_support()
            .h(px(24.0))
            .flex_1()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(R3))
            .border(px(1.0))
            .border_color(if active {
                color::ACCENT
            } else {
                color::FIELD_BORDER
            })
            .bg(color::FIELD)
            .when(!locked, |el| {
                el.hover(|s| s.bg(ui::HOVER_FILL))
                    .active(|s| s.bg(ui::PRESS_FILL))
                    .on_click(
                        cx.listener(move |app, _: &gpui_kit::ClickEvent, _window, cx| {
                            let _ = app.set_text_align(target, cx);
                        }),
                    )
            })
            .child(
                Icon::default()
                    .data(icon)
                    .size(px(14.0))
                    .text_color(if active {
                        color::ACCENT
                    } else {
                        color::TEXT_DIM
                    }),
            )
    };
    v_flex()
        .id("properties-typography")
        .test_support()
        .w_full()
        .flex_shrink_0()
        .px(px(PAD_X))
        .py(px(PAD_Y))
        .border_b(px(1.0))
        .border_color(color::DIVIDER)
        .when(locked, |el| el.opacity(0.5))
        .child(section_header(
            icons::TYPE,
            &String::from(t!("properties.typography")),
        ))
        .child(
            v_flex().mt(px(HEADER_GAP)).gap(px(8.0)).w_full().children([
                ui::prop_row(&String::from(t!("properties.font")), {
                    crate::views::option_bar::controls::font_picker_control(
                        "prop-text-font",
                        true,
                        true,
                        locked,
                        state,
                        cx,
                    )
                })
                .into_any_element(),
                ui::prop_row(
                    &String::from(t!("properties.sizeAndWeight")),
                    h_flex()
                        .flex_1()
                        .gap(px(SLOT_GAP))
                        .child(ui::live_num_field(
                            "prop-text-size",
                            None,
                            &format!("{font_size:.0}"),
                            Some("px"),
                            editing("prop-text-size").as_ref(),
                            focus_for("prop-text-size"),
                            crate::app::App::begin_text_property_field,
                            cx,
                        ))
                        .child(crate::views::option_bar::controls::live_select_full_width(
                            "prop-text-weight",
                            crate::app::tool_settings::TEXT_WEIGHT_LABELS[weight_index].to_string(),
                            &crate::app::tool_settings::TEXT_WEIGHT_LABELS,
                            if open == Some("prop-text-weight") {
                                cursor
                            } else {
                                weight_index
                            },
                            open == Some("prop-text-weight"),
                            locked,
                            panel_bounds.clone(),
                            cx,
                        )),
                )
                .into_any_element(),
                ui::prop_row(
                    &String::from(t!("properties.styleAndAlign")),
                    h_flex()
                        .flex_1()
                        .gap(px(SLOT_GAP))
                        .child(
                            div()
                                .id("prop-text-italic")
                                .test_support()
                                .h(px(24.0))
                                .w(px(28.0))
                                .flex_shrink_0()
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(px(R3))
                                .border(px(1.0))
                                .border_color(if italic {
                                    color::ACCENT
                                } else {
                                    color::FIELD_BORDER
                                })
                                .bg(color::FIELD)
                                .when(!locked, |el| {
                                    el.hover(|s| s.bg(ui::HOVER_FILL))
                                        .active(|s| s.bg(ui::PRESS_FILL))
                                        .on_click(cx.listener(
                                            |app, _: &gpui_kit::ClickEvent, _window, cx| {
                                                let _ = app.toggle_text_italic(cx);
                                            },
                                        ))
                                })
                                .child(
                                    div()
                                        .italic()
                                        .font_family(ui::FONT_UI)
                                        .text_size(px(11.0))
                                        .text_color(color::TEXT)
                                        .child("I"), // i18n-exempt: style glyph
                                ),
                        )
                        .child(
                            div()
                                .id("prop-text-underline")
                                .test_support()
                                .h(px(24.0))
                                .w(px(28.0))
                                .flex_shrink_0()
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(px(R3))
                                .border(px(1.0))
                                .border_color(if underline {
                                    color::ACCENT
                                } else {
                                    color::FIELD_BORDER
                                })
                                .bg(color::FIELD)
                                .when(!locked, |el| {
                                    el.hover(|s| s.bg(ui::HOVER_FILL))
                                        .active(|s| s.bg(ui::PRESS_FILL))
                                        .on_click(cx.listener(
                                            |app, _: &gpui_kit::ClickEvent, _window, cx| {
                                                let _ = app.toggle_text_underline(cx);
                                            },
                                        ))
                                })
                                .child(
                                    div()
                                        .underline()
                                        .font_family(ui::FONT_UI)
                                        .text_size(px(11.0))
                                        .text_color(color::TEXT)
                                        .child("U"), // i18n-exempt: style glyph
                                ),
                        )
                        .child(align_button(
                            "prop-text-align-left",
                            icons::ALIGN_TEXT_LEFT,
                            TextAlign::Left,
                            align == TextAlign::Left,
                            cx,
                        ))
                        .child(align_button(
                            "prop-text-align-center",
                            icons::ALIGN_TEXT_CENTER,
                            TextAlign::Center,
                            align == TextAlign::Center,
                            cx,
                        ))
                        .child(align_button(
                            "prop-text-align-right",
                            icons::ALIGN_TEXT_RIGHT,
                            TextAlign::Right,
                            align == TextAlign::Right,
                            cx,
                        )),
                )
                .into_any_element(),
                ui::prop_row(
                    &String::from(t!("properties.boxMode")),
                    crate::views::option_bar::controls::live_select_full_width(
                        "prop-text-box-mode",
                        if area_active {
                            "Fixed Box".to_string() // i18n-exempt: not in catalog
                        } else {
                            "Auto Width".to_string() // i18n-exempt: not in catalog
                        },
                        &["Auto Width", "Fixed Box"], // i18n-exempt: not in catalog
                        box_mode_active(open, cursor, area_active),
                        open == Some("prop-text-box-mode"),
                        locked,
                        panel_bounds.clone(),
                        cx,
                    ),
                )
                .into_any_element(),
                ui::prop_row(
                    &String::from(t!("properties.spacing")),
                    h_flex()
                        .flex_1()
                        .gap(px(SLOT_GAP))
                        .child(ui::live_num_field(
                            "prop-text-line-height",
                            Some("Line H"),
                            &format!("{line_height:.1}"),
                            None,
                            editing("prop-text-line-height").as_ref(),
                            focus_for("prop-text-line-height"),
                            crate::app::App::begin_text_property_field,
                            cx,
                        ))
                        .child(ui::live_num_field(
                            "prop-text-letter-spacing",
                            Some("Letter"),
                            &format!("{letter_spacing:.0}"),
                            Some("px"),
                            editing("prop-text-letter-spacing").as_ref(),
                            focus_for("prop-text-letter-spacing"),
                            crate::app::App::begin_text_property_field,
                            cx,
                        )),
                )
                .into_any_element(),
                ui::prop_row(
                    &String::from(t!("properties.colorAndStroke")),
                    h_flex()
                        .flex_1()
                        .gap(px(SLOT_GAP))
                        .child(
                            div()
                                .id("prop-text-color")
                                .test_support()
                                .size(px(24.0))
                                .flex_shrink_0()
                                .rounded(px(R3))
                                .border(px(1.0))
                                .border_color(color::FIELD_BORDER)
                                .bg(crate::palette::hsla(color))
                                .when(!locked, |el| {
                                    el.on_click(cx.listener(
                                        |app, _: &gpui_kit::ClickEvent, window, cx| {
                                            app.open_color_picker(
                                                crate::state::ColorTarget::Text,
                                                window,
                                                cx,
                                            );
                                        },
                                    ))
                                }),
                        )
                        .child(
                            div()
                                .id("prop-text-stroke")
                                .test_support()
                                .h(px(24.0))
                                .flex_1()
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(px(R3))
                                .border(px(1.0))
                                .border_color(if stroke_on {
                                    color::ACCENT
                                } else {
                                    color::FIELD_BORDER
                                })
                                .bg(color::FIELD)
                                .when(!locked, |el| {
                                    el.hover(|s| s.bg(ui::HOVER_FILL))
                                        .active(|s| s.bg(ui::PRESS_FILL))
                                        .on_click(cx.listener(
                                            |app, _: &gpui_kit::ClickEvent, _window, cx| {
                                                app.toggle_text_stroke(cx);
                                            },
                                        ))
                                })
                                .child(
                                    div()
                                        .text_size(px(11.0))
                                        .font_weight(FontWeight(700.))
                                        .text_color(if stroke_on {
                                            color::TEXT
                                        } else {
                                            color::TEXT_DIM
                                        })
                                        .child(String::from(t!("properties.stroke"))),
                                ),
                        ),
                )
                .into_any_element(),
            ]),
        )
}

/// The highlighted box-mode row: the keyboard cursor while the list is open.
fn box_mode_active(open: Option<&str>, cursor: usize, area_active: bool) -> usize {
    if open == Some("prop-text-box-mode") {
        cursor
    } else {
        usize::from(area_active)
    }
}

#[cfg(test)]
mod tests {
    use super::box_mode_active;

    #[test]
    fn the_open_box_mode_list_highlights_the_keyboard_cursor() {
        assert_eq!(box_mode_active(None, 0, true), 1);
        assert_eq!(box_mode_active(None, 0, false), 0);
        assert_eq!(
            box_mode_active(Some("prop-text-box-mode"), 0, true),
            0,
            "the arrow cursor wins while the list is open"
        );
        assert_eq!(box_mode_active(Some("prop-text-box-mode"), 1, false), 1);
    }
}
