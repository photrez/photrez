use super::*;

/// The box-mode list's fixed-box label.
const BOX_MODE_AREA: &str = "Fixed Box"; // i18n-exempt: not in catalog

// ── Text ───────────────────────────────────────────────────────────────────────

/// The text bar's font-family trigger; the stack is fixed, so it is read-only.
pub(in super::super) fn font_family_button() -> impl IntoElement {
    div()
        .id("opt-font-family")
        .test_support()
        .h(px(CTRL_H))
        .flex_shrink_0()
        .h_flex()
        .items_center()
        .gap(px(GAP))
        .rounded(px(RADIUS))
        .border_1()
        .border_color(color::BORDER)
        .bg(color::FIELD)
        .px(px(PILL_PX))
        .text_size(px(TEXT_SM))
        .font_weight(FontWeight(500.))
        .opacity(0.55)
        .child(
            div()
                .text_size(px(TEXT_13))
                .font_weight(FontWeight(700.))
                .text_color(color::ACCENT)
                .font_family("Arial") // i18n-exempt: technical token
                .child("Aa"), // i18n-exempt: glyph or symbol
        )
        .child(
            div()
                .font_family("Arial") // i18n-exempt: technical token
                .text_color(color::WHITE)
                .child("Arial"), // i18n-exempt: technical token
        )
}

/// The text bar's font-size field. Clicking starts an inline edit; valid
/// keystrokes commit live, Enter ends, Escape restores the value.
pub(in super::super) fn font_size_field(
    size: f64,
    editing: Option<String>,
    focus: Option<gpui_kit::FocusHandle>,
    cx: &gpui_kit::Context<crate::app::App>,
) -> impl IntoElement {
    let active = editing.is_some();
    let text = match editing {
        Some(buffer) if buffer.is_empty() => "|".to_string(),
        Some(buffer) => format!("{buffer}|"),
        None => format!("{size:.0}"),
    };
    let mut field = h_flex()
        .id("opt-text-size")
        .test_support()
        .h(px(CTRL_H))
        .flex_shrink_0()
        .items_center()
        .rounded(px(RADIUS))
        .border_1()
        .border_color(color::BORDER)
        .shadow(ui::ring_cue(active))
        .bg(color::FIELD)
        .px(px(FIELD_PX))
        .on_click(cx.listener(|app, _: &gpui_kit::ClickEvent, window, cx| {
            app.begin_text_size_field(window, cx);
        }))
        .child(
            div()
                .w(px(SIZE_INPUT_W))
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
                    "opt-text-size",
                    event,
                    window,
                    move |app, window, cx| {
                        app.begin_text_size_field(window, cx);
                    },
                    cx,
                );
            },
        ));
    }
    field
}

/// A text bar toggle button with live state and a click handler.
pub(in super::super) fn text_toggle_action(
    id: &'static str,
    glyph: Div,
    active: bool,
    cx: &gpui_kit::Context<crate::app::App>,
    on_click: impl Fn(&mut crate::app::App, &mut gpui_kit::Context<crate::app::App>) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .test_support()
        .h(px(BTN))
        .w(px(BTN))
        .flex_shrink_0()
        .h_flex()
        .items_center()
        .justify_center()
        .rounded(px(RADIUS))
        .border_1()
        .border_color(color::BORDER)
        .bg(if active { ACCENT_20 } else { FIELD_40 })
        .hover(|s| s.bg(if active { ACCENT_20 } else { color::FIELD }))
        .text_color(if active { color::WHITE } else { ZINC })
        .on_click(cx.listener(move |app, _: &gpui_kit::ClickEvent, _window, cx| on_click(app, cx)))
        .child(glyph)
}

/// A text-align icon button with live state and a click handler.
pub(in super::super) fn text_icon_action(
    id: &'static str,
    icon: &'static [u8],
    active: bool,
    cx: &gpui_kit::Context<crate::app::App>,
    on_click: impl Fn(&mut crate::app::App, &mut gpui_kit::Context<crate::app::App>) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .test_support()
        .h(px(BTN))
        .w(px(BTN))
        .flex_shrink_0()
        .h_flex()
        .items_center()
        .justify_center()
        .rounded(px(RADIUS))
        .border_1()
        .border_color(color::BORDER)
        .bg(if active { ACCENT_20 } else { FIELD_40 })
        .hover(|s| s.bg(if active { ACCENT_20 } else { color::FIELD }))
        .on_click(cx.listener(move |app, _: &gpui_kit::ClickEvent, _window, cx| on_click(app, cx)))
        .child(
            Icon::default()
                .data(icons::with_stroke(icon, STROKE_DROPDOWN))
                .size(px(ICON_MD))
                .text_color(if active { color::ACCENT } else { ZINC }),
        )
}

/// The text bar's box-mode control: the trigger plus a two-item list.
/// Opening routes through the bar's single-open select slot, so Escape and
/// an outside click dismiss it like the other dropdowns. The current mode is
/// read from the live text-edit session; with no session the resting point
/// mode is shown.
pub(in super::super) fn box_mode_control(
    state: &gpui_kit::Entity<AppState>,
    cx: &gpui_kit::Context<crate::app::App>,
) -> impl IntoElement {
    use photrez_core::document::layer_params::TextBoxMode;
    let (open, area_active, cursor) = {
        let s = state.read(cx);
        let session_area = s
            .text_edit
            .as_ref()
            .map(|session| session.data.box_mode == TextBoxMode::Area);
        // The stored mode belongs to a text target; with none, show Point.
        let text_target =
            session_area.is_some() || s.selected_layer_type.as_deref() == Some("text");
        (
            s.open_select == Some("opt-box-mode"),
            session_area.unwrap_or(text_target && s.selected_text_box_mode == TextBoxMode::Area),
            s.select_cursor,
        )
    };
    let highlight = box_mode_highlight(open, cursor, area_active);
    let label = if area_active { BOX_MODE_AREA } else { BOX_MODE };
    let trigger = div()
        .id("opt-box-mode")
        .test_support()
        .h(px(CTRL_H))
        .flex_shrink_0()
        .h_flex()
        .items_center()
        .justify_between()
        .gap(px(GAP))
        .rounded(px(RADIUS))
        .border_1()
        .border_color(color::BORDER)
        .bg(color::FIELD)
        .px(px(PILL_PX))
        .text_size(px(TEXT_SM))
        .font_weight(FontWeight(500.))
        .on_click(
            cx.listener(move |app, _: &gpui_kit::ClickEvent, window, cx| {
                app.toggle_select("opt-box-mode", usize::from(area_active), 2, window, cx);
            }),
        )
        .child(div().text_color(color::WHITE).child(label))
        .child(chevron_175());
    let mut wrapper = div().relative().flex_shrink_0().child(trigger);
    if open {
        wrapper = wrapper.child(gpui_kit::deferred(SelectPanelSurface::new(
            box_mode_list(highlight, cx),
            state.read(cx).bounds.select_panel.clone(),
        )));
    }
    wrapper
}

/// The highlighted row: the keyboard cursor while the list is open.
fn box_mode_highlight(open: bool, cursor: usize, area_active: bool) -> usize {
    if open {
        cursor
    } else {
        usize::from(area_active)
    }
}

/// The list itself: a popover on the `#1D2026` panel fill, with Auto Width and
/// Fixed Box; the current mode carries the accent tint and check.
fn box_mode_list(highlighted: usize, cx: &gpui_kit::Context<crate::app::App>) -> impl IntoElement {
    gpui_kit::base::v_flex()
        .id("opt-box-mode-panel")
        .test_support()
        .absolute()
        .top(px(CTRL_H + 6.0))
        .left(px(0.0))
        .w(px(112.0))
        .rounded(px(6.0))
        .border_1()
        .border_color(color::BORDER)
        .bg(color::PANEL)
        .py(px(4.0))
        .occlude()
        .shadow(vec![
            BoxShadow::new(px(0.), px(6.), SHADOW_XS).blur_radius(px(18.)),
        ])
        .child(box_mode_row(
            "opt-box-mode-point",
            BOX_MODE,
            highlighted == 0,
            false,
            cx,
        ))
        .child(box_mode_row(
            "opt-box-mode-area",
            BOX_MODE_AREA,
            highlighted == 1,
            true,
            cx,
        ))
}

/// One box-mode row: the click patches the layer and session, then closes the list.
fn box_mode_row(
    id: &'static str,
    label: &'static str,
    active: bool,
    area: bool,
    cx: &gpui_kit::Context<crate::app::App>,
) -> impl IntoElement {
    div()
        .id(id)
        .test_support()
        .w_full()
        .h_flex()
        .h(px(26.0))
        .items_center()
        .justify_between()
        .px(px(10.0))
        .text_size(px(11.5))
        .text_color(if active { color::ACCENT } else { ZINC })
        .font_weight(if active {
            FontWeight(600.)
        } else {
            FontWeight(400.)
        })
        .hover(|s| s.bg(ui::MENU_ROW_HOVER_FILL))
        .active(|s| s.bg(ui::MENU_ROW_HOVER_FILL))
        .on_click(
            cx.listener(move |app, _: &gpui_kit::ClickEvent, _window, cx| {
                app.set_text_box_mode(area, cx);
                app.close_select(cx);
            }),
        )
        .child(div().child(label))
        .when(active, |el| {
            el.child(
                Icon::default()
                    .data(icons::CHECK)
                    .size(px(ICON_SM))
                    .text_color(color::ACCENT),
            )
        })
}

/// The text bar's colour swatch: the selected text layer's colour in edit
/// mode, the paint foreground in draw mode. Clicking opens the picker on the
/// colour it shows.
pub(in super::super) fn text_color_swatch(
    state: &gpui_kit::Entity<AppState>,
    cx: &gpui_kit::Context<crate::app::App>,
) -> impl IntoElement {
    let shown = {
        let s = state.read(cx);
        s.selected_text_color.unwrap_or(s.fg_color)
    };
    div()
        .id("opt-text-color")
        .test_support()
        .size(px(BTN))
        .flex_shrink_0()
        .rounded(px(RADIUS))
        .border_1()
        .border_color(color::BORDER)
        .bg(crate::palette::hsla(shown))
        .shadow(vec![ring_white_20()])
        .on_click(cx.listener(|app, _: &gpui_kit::ClickEvent, window, cx| {
            app.open_color_picker(crate::state::ColorTarget::Text, window, cx);
        }))
}

#[cfg(test)]
mod tests {
    use super::box_mode_highlight;

    #[test]
    fn the_open_box_mode_list_follows_the_keyboard_cursor() {
        assert_eq!(box_mode_highlight(false, 0, true), 1);
        assert_eq!(box_mode_highlight(false, 0, false), 0);
        assert_eq!(
            box_mode_highlight(true, 0, true),
            0,
            "the keyboard cursor wins while the list is open"
        );
        assert_eq!(box_mode_highlight(true, 1, false), 1);
    }
}
