use rust_i18n::t;

use super::*;

/// With no layer, a full-canvas 800x600 base at 0,0, unscaled; live values come from `App::transform_readout`.
pub(super) const REST_X: &str = "0";
pub(super) const REST_Y: &str = "0";
pub(super) const REST_W: &str = "800";
pub(super) const REST_H: &str = "600";
pub(super) const REST_R: &str = "0";
pub(super) const REST_SCALE: &str = "100";

pub(super) fn opacity_text(opacity: f64) -> String {
    format!("{} %", (opacity * 100.).round())
}

pub(super) fn opacity_percent(opacity: f64) -> f32 {
    (opacity.clamp(0., 1.) * 100.).round() as f32
}

pub(super) fn row_text(value: Option<f64>, rest: &str) -> String {
    match value {
        Some(value) => format!("{}", value.round()),
        None => rest.to_string(),
    }
}

pub(super) fn section(
    state: &gpui_kit::Entity<crate::state::AppState>,
    readout: Option<crate::state::LayerTransformReadout>,
    cx: &Context<crate::app::App>,
) -> Div {
    // Effective locks come from the readout, so a Background still shows its hint.
    let status = readout.and_then(|readout| {
        if readout.locked {
            Some((
                "properties-status-layer-locked",
                String::from(t!("properties.layerLockedTransform")),
            ))
        } else if readout.lock_position && readout.lock_rotation {
            Some((
                "properties-status-pos-rot",
                String::from(t!("properties.posRotLocked")),
            ))
        } else if readout.lock_position {
            Some((
                "properties-status-pos",
                String::from(t!("properties.posLocked")),
            ))
        } else if readout.lock_rotation {
            Some((
                "properties-status-rot",
                String::from(t!("properties.rotLocked")),
            ))
        } else {
            None
        }
    });
    let (session, constrain, opacity, slider_bounds, slider_capture, track_focus) = {
        let s = state.read(cx);
        (
            s.num_field.clone(),
            s.constrain_ratio,
            s.layer_opacity,
            s.bounds.opacity_slider.clone(),
            s.bounds.slider_capture.clone(),
            s.slider_focus_for(crate::state::SliderTarget::LayerOpacity),
        )
    };
    let editing = |id: &'static str| crate::views::option_bar::editing_value(session.as_ref(), id);
    let open = crate::app::App::begin_transform_field;
    let (locked, lock_position, lock_rotation) = readout
        .map(|readout| (readout.locked, readout.lock_position, readout.lock_rotation))
        .unwrap_or((false, false, false));
    let focus_for = |id: &'static str| state.read(cx).num_field_focus_for(id);
    // Same slider host as the option bar: shared pointer capture, arrow keys step one percent.
    let track = h_flex()
        .id("prop-opacity-track")
        .test_support()
        .flex_1()
        .h(px(24.0))
        .items_center()
        .aria_label(String::from(t!("tools.options.opacity")))
        .child(ui::slider(
            opacity_percent(opacity),
            None,
            ui::SliderKind::Alpha,
            false,
        ));
    let track = crate::views::option_bar::slider_surface::track_focus_and_keys(
        track,
        &track_focus,
        crate::state::SliderTarget::LayerOpacity,
        cx,
    );
    let opacity_surface = crate::views::option_bar::slider_surface::BarSliderSurface::new(
        track,
        cx.entity().downgrade(),
        crate::state::SliderTarget::LayerOpacity,
        slider_bounds,
        slider_capture,
        track_focus,
    );
    v_flex()
        .w_full()
        .flex_shrink_0()
        .px(px(PAD_X))
        .py(px(PAD_Y))
        .border_b(px(1.0))
        .border_color(color::DIVIDER)
        .child(section_header(
            icons::MOVE,
            &String::from(t!("properties.transform")),
        ))
        .when(status.is_some(), move |el| match status {
            Some((id, message)) => el.child(status_hint(id, message)),
            None => el,
        })
        .child(
            v_flex().mt(px(HEADER_GAP)).gap(px(8.0)).w_full().children([
                ui::prop_row(
                    &String::from(t!("properties.position")),
                    h_flex()
                        .flex_1()
                        .gap(px(SLOT_GAP))
                        .child(dimmed(
                            !(locked || lock_position),
                            ui::live_num_field(
                                "prop-x",
                                Some("X"), // i18n-exempt: technical token (field label glyph)
                                &row_text(readout.map(|layer| layer.x), REST_X),
                                Some("px"), // i18n-exempt: technical token (unit)
                                editing("prop-x").as_deref(),
                                focus_for("prop-x"),
                                open,
                                cx,
                            ),
                        ))
                        .child(dimmed(
                            !(locked || lock_position),
                            ui::live_num_field(
                                "prop-y",
                                Some("Y"), // i18n-exempt: technical token (field label glyph)
                                &row_text(readout.map(|layer| layer.y), REST_Y),
                                Some("px"), // i18n-exempt: technical token (unit)
                                editing("prop-y").as_deref(),
                                focus_for("prop-y"),
                                open,
                                cx,
                            ),
                        )),
                )
                .into_any_element(),
                // Size fields commit a scale; the link decides whether the other axis follows.
                ui::prop_row(
                    &String::from(t!("tools.options.size")),
                    h_flex()
                        .flex_1()
                        .gap(px(SLOT_GAP))
                        .child(dimmed(
                            !locked,
                            ui::live_num_field(
                                "prop-w",
                                Some("W"), // i18n-exempt: technical token (field label glyph)
                                &row_text(readout.map(|layer| layer.width), REST_W),
                                Some("px"), // i18n-exempt: technical token (unit)
                                editing("prop-w").as_deref(),
                                focus_for("prop-w"),
                                open,
                                cx,
                            ),
                        ))
                        .child(dimmed(
                            !locked,
                            ui::live_num_field(
                                "prop-h",
                                Some("H"), // i18n-exempt: technical token (field label glyph)
                                &row_text(readout.map(|layer| layer.height), REST_H),
                                Some("px"), // i18n-exempt: technical token (unit)
                                editing("prop-h").as_deref(),
                                focus_for("prop-h"),
                                open,
                                cx,
                            ),
                        ))
                        .child(constrain_toggle(constrain, cx)),
                )
                .into_any_element(),
                ui::prop_row(
                    &String::from(t!("properties.rotation")),
                    dimmed(
                        !(locked || lock_rotation),
                        ui::live_num_field(
                            "prop-r",
                            Some("R"), // i18n-exempt: technical token (field label glyph)
                            &row_text(readout.map(|layer| layer.rotation), REST_R),
                            Some("deg"), // i18n-exempt: technical token (unit)
                            editing("prop-r").as_deref(),
                            focus_for("prop-r"),
                            open,
                            cx,
                        ),
                    ),
                )
                .into_any_element(),
                ui::prop_row(
                    &String::from(t!("properties.scale")),
                    h_flex()
                        .flex_1()
                        .gap(px(SLOT_GAP))
                        .child(ui::num_field(
                            Some("X"), // i18n-exempt: technical token (field label glyph)
                            None,
                            &row_text(readout.map(|layer| layer.scale_x * 100.), REST_SCALE),
                            Some("%"), // i18n-exempt: technical token (unit)
                        ))
                        .child(ui::num_field(
                            Some("Y"), // i18n-exempt: technical token (field label glyph)
                            None,
                            &row_text(readout.map(|layer| layer.scale_y * 100.), REST_SCALE),
                            Some("%"), // i18n-exempt: technical token (unit)
                        )),
                )
                .into_any_element(),
                ui::prop_row(
                    &String::from(t!("tools.options.opacity")),
                    h_flex()
                        .flex_1()
                        .items_center()
                        .gap(px(10.0))
                        // `h_flex` + `items_center` centres the 4px track in its 24px row.
                        // The surface stays mounted while locked; its handler is
                        // what ignores the edit.
                        .child(dimmed(!locked, opacity_surface))
                        .child(
                            div()
                                .id("prop-opacity-value")
                                .test_support()
                                .w(px(44.0))
                                .flex_shrink_0()
                                .text_right()
                                .text_size(px(12.0))
                                .font_family(ui::FONT_UI)
                                .text_color(color::TEXT)
                                .child(opacity_text(opacity)),
                        ),
                )
                .into_any_element(),
                ui::prop_row(
                    &String::from(t!("properties.actions")),
                    h_flex().flex_1().gap(px(6.0)).children(
                        ACTIONS
                            .iter()
                            .zip(ACTION_HANDLERS)
                            .map(|(&(svg, key), (id, action))| {
                                let enabled = readout
                                    .is_some_and(|readout| !readout.locked && !readout.background);
                                wired_action_button(
                                    svg,
                                    id,
                                    String::from(t!(key)),
                                    enabled,
                                    cx,
                                    *action,
                                )
                            }),
                    ),
                )
                .into_any_element(),
                ui::prop_row(
                    "Quick", // i18n-exempt: not in catalog (the 0.1.0 release's label read "Quick Actions", so this is not byte-identical to it)
                    h_flex().flex_1().gap(px(4.0)).children({
                        let (position_enabled, rotation_enabled) = match readout {
                            Some(readout) => (
                                !readout.locked && !readout.lock_position,
                                !readout.locked && !readout.lock_rotation,
                            ),
                            None => (false, false),
                        };
                        let handlers: [ActionHandler; 5] = [
                            |app, cx| app.align_selected_layers(1, cx),
                            |app, cx| app.align_selected_layers(4, cx),
                            |app, cx| app.fit_selected_layers_to_canvas(cx),
                            |app, cx| app.rotate_selected_layers_90(false, cx),
                            |app, cx| app.rotate_selected_layers_90(true, cx),
                        ];
                        QUICK_ACTIONS.iter().enumerate().zip(handlers).map(
                            move |((index, &(id, svg, key)), handler)| {
                                let enabled = if index >= QUICK_ACTIONS.len() - 2 {
                                    rotation_enabled
                                } else {
                                    position_enabled
                                };
                                quick_action_button(
                                    state,
                                    id,
                                    svg,
                                    String::from(t!(key)),
                                    enabled,
                                    cx,
                                    handler,
                                )
                            },
                        )
                    }),
                )
                .into_any_element(),
            ]),
        )
}

/// A field slot that dims when the layer lock makes it non-editable.
fn dimmed(enabled: bool, el: impl IntoElement) -> Div {
    div()
        .flex_1()
        .min_w(px(0.0))
        .when(!enabled, |el| el.opacity(0.35))
        .child(el)
}

/// Accent link while axes are held together, dim unlink while free; writes the same state as the Move bar's ratio button.
fn constrain_toggle(on: bool, cx: &Context<crate::app::App>) -> impl IntoElement {
    div()
        .id("prop-constrain-ratio")
        .test_support()
        .w(px(BTN))
        .h(px(BTN))
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .rounded(px(R3))
        .hover(|s| s.bg(ui::HOVER_FILL))
        .active(|s| s.bg(ui::PRESS_FILL))
        .aria_label("Constrain proportions") // i18n-exempt: hardcoded accessible name
        .on_click(cx.listener(|app, _: &gpui_kit::ClickEvent, _window, cx| {
            app.toggle_constrain_ratio(cx);
        }))
        .child(
            Icon::default()
                .data(if on { icons::LINK } else { icons::UNLINK })
                .size(px(14.0))
                .text_color(if on { color::ACCENT } else { color::TEXT_DIM }),
        )
}
