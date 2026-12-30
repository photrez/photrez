use super::*;
use rust_i18n::t;

/// The trigger's 4px active-value dot: flat, zero glow.
fn more_active_dot() -> Div {
    div()
        .absolute()
        .top(px(3.0))
        .right(px(3.0))
        .size(px(4.0))
        .rounded_full()
        .bg(color::ACCENT)
}

/// The overflow trigger: a compact chip with an open state and an active-value dot.
pub(super) fn more_dropdown_button(
    open: bool,
    hidden_active: bool,
    focus: Option<gpui_kit::FocusHandle>,
    cx: &Context<crate::app::App>,
) -> impl IntoElement {
    let trigger =
        div()
            .id("opt-more")
            .test_support()
            .relative()
            .h(px(CTRL_H))
            .w(px(26.0))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(RADIUS))
            .border_1()
            .border_color(if open {
                color::FIELD_BORDER
            } else {
                color::BORDER.opacity(0.6)
            })
            .bg(if open {
                color::FIELD
            } else {
                color::FIELD.opacity(0.45)
            })
            .text_color(if open { color::TEXT } else { color::TEXT_DIM })
            .hover(|style| style.bg(ui::HOVER_FILL).text_color(color::TEXT))
            .aria_label(String::from(t!("tools.options.moreOptions")))
            .on_key_down(
                cx.listener(|app, event: &gpui_kit::KeyDownEvent, window, cx| {
                    if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                        cx.stop_propagation();
                        app.toggle_more_menu(window, cx);
                    }
                }),
            )
            .on_click(cx.listener(|app, _: &gpui_kit::ClickEvent, window, cx| {
                app.toggle_more_menu(window, cx)
            }))
            .child(Icon::default().data(icons::MORE).size(px(ICON_LG)))
            .when(hidden_active, |el| el.child(more_active_dot()));
    match focus {
        Some(handle) => ui::tabbable_focus(trigger, &handle),
        None => trigger,
    }
}

/// The two interior grammars: an inspector flyout or a pure action menu.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum MoreSurface {
    Inspector,
    ActionMenu,
}

/// The overflow trigger plus its deferred panel; the panel publishes its rect for click-away.
pub(super) fn more_dropdown_overflow(
    open: bool,
    hidden_active: bool,
    panel_w: f32,
    surface: MoreSurface,
    state: &gpui_kit::Entity<AppState>,
    cx: &Context<crate::app::App>,
    panel_body: impl IntoElement,
) -> Div {
    let trigger = tooltip(
        state,
        "opt-more",
        String::from(t!("tools.options.moreOptions")),
        None,
        cx,
        more_dropdown_button(
            open,
            hidden_active,
            state.read(cx).focus.more_trigger.clone(),
            cx,
        ),
    );
    // The panel opens leftward whenever it would cross the canvas column.
    let trigger_bounds = state.read(cx).bounds.more_trigger.clone();
    let anchor_right = trigger_bounds
        .get()
        .is_some_and(|trigger| f32::from(trigger.origin.x) + panel_w > canvas_right() - 4.0);
    // The panel is painted through `deferred`, i.e. after the normal tree, so
    // it would cover a modal that opened while it was still open. Hide it for
    // the lifetime of any dialog; the trigger itself stays put.
    let modal_open = state.read(cx).active_dialog.is_some();
    let mut wrapper = div()
        .relative()
        .flex_shrink_0()
        .child(trigger)
        .on_children_prepainted(move |children, _, _| {
            if let Some(bounds) = children.first() {
                trigger_bounds.set(Some(*bounds));
            }
        });
    if open && !modal_open {
        let panel = div()
            .id("opt-more-panel")
            .test_support()
            .absolute()
            .top(px(CTRL_H + 4.0))
            .when(anchor_right, |el| el.right(px(0.0)))
            .when(!anchor_right, |el| el.left(px(0.0)))
            .w(px(panel_w))
            .flex()
            .flex_col()
            .when(surface == MoreSurface::Inspector, |el| el.p(px(10.0)))
            .when(surface == MoreSurface::ActionMenu, |el| el.py(px(4.0)))
            .rounded(px(6.0))
            .border_1()
            .border_color(color::FIELD_BORDER)
            .bg(color::PANEL)
            .occlude()
            .shadow(ui::shadow_popover())
            .child(panel_body);
        wrapper = wrapper.child(gpui_kit::deferred(SelectPanelSurface::new(
            panel,
            state.read(cx).bounds.more_panel.clone(),
        )));
    }
    wrapper
}

/// The overflow panel's 10px bold uppercase group caption.
pub(super) fn overflow_caption(label: &str) -> Div {
    div()
        .text_size(px(TEXT_XS))
        .font_weight(FontWeight(700.))
        .text_color(color::TEXT_DIM)
        .child(label.to_uppercase())
}

/// A 2-column inspector row: muted label left, control right.
pub(super) fn inspector_field_row(label: String, control: impl IntoElement) -> Div {
    h_flex()
        .w_full()
        .items_center()
        .justify_between()
        .gap(px(GAP))
        .child(dim_span(&label))
        .child(control)
}

/// One overflow group row: a recessed strip around the ghost icon buttons.
pub(super) fn overflow_group_row() -> Div {
    h_flex()
        .items_center()
        .gap(px(1.0))
        .p(px(2.0))
        .rounded(px(RADIUS))
        .bg(color::BG)
}

/// A borderless 28x26 ghost icon button; disabled rows ignore pointer events.
pub(super) fn overflow_icon_button(
    id: &'static str,
    icon: &'static [u8],
    enabled: bool,
    cx: &Context<crate::app::App>,
    on_click: impl Fn(&mut crate::app::App, &mut Context<crate::app::App>) + 'static,
) -> impl IntoElement {
    let mut button = div()
        .id(id)
        .test_support()
        .h(px(26.0))
        .w(px(28.0))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(RADIUS_SM))
        .text_color(color::TEXT_DIM)
        .child(
            Icon::default()
                .data(icons::with_stroke(icon, STROKE_ICON))
                .size(px(ICON_LG)),
        );
    if enabled {
        button = button
            .hover(|s| s.bg(color::FIELD).text_color(color::TEXT))
            .active(|s| s.bg(ui::PRESS_FILL))
            .on_click(
                cx.listener(move |app, _: &gpui_kit::ClickEvent, _window, cx| on_click(app, cx)),
            );
    } else {
        button = button.opacity(0.35);
    }
    button
}

pub(super) fn overflow_icon_toggle(
    id: &'static str,
    icon: &'static [u8],
    enabled: bool,
    active: bool,
    cx: &Context<crate::app::App>,
    on_click: impl Fn(&mut crate::app::App, &mut Context<crate::app::App>) + 'static,
) -> impl IntoElement {
    let lit = enabled && active;
    let mut button = div()
        .id(id)
        .test_support()
        .aria_selected(lit)
        .h(px(26.0))
        .w(px(28.0))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(RADIUS_SM))
        .when(lit, |el| {
            el.bg(color::ACCENT_15)
                .border_1()
                .border_color(color::ACCENT.opacity(0.45))
                .text_color(color::ACCENT)
        })
        .when(!lit, |el| el.text_color(color::TEXT_DIM))
        .child(
            Icon::default()
                .data(icons::with_stroke(icon, STROKE_ICON))
                .size(px(ICON_LG)),
        );
    if enabled {
        button = button
            .hover(move |s| {
                if lit {
                    s.bg(color::ACCENT_15).text_color(color::ACCENT)
                } else {
                    s.bg(color::FIELD).text_color(color::TEXT)
                }
            })
            .active(|s| s.bg(ui::PRESS_FILL))
            .on_click(
                cx.listener(move |app, _: &gpui_kit::ClickEvent, _window, cx| on_click(app, cx)),
            );
    } else {
        button = button.opacity(0.35);
    }
    button
}

/// A labelled action button inside the overflow panel (24px tall, 3px
/// radius, field border and fill). `enabled` is the gate: a
/// missing selection or a locked layer leaves the row inert and dimmed.
pub(super) fn overflow_action_button(
    id: &'static str,
    label: String,
    icon: Option<&'static [u8]>,
    enabled: bool,
    full_width: bool,
    cx: &Context<crate::app::App>,
    on_click: impl Fn(&mut crate::app::App, &mut Context<crate::app::App>) + 'static,
) -> impl IntoElement {
    let mut button = div()
        .id(id)
        .test_support()
        .h(px(CTRL_H))
        .flex_shrink_0()
        .h_flex()
        .items_center()
        .justify_center()
        .gap(px(ITEM_GAP))
        .rounded(px(RADIUS_SM))
        .px(px(FIELD_PX))
        .text_size(px(TEXT_SM))
        .font_weight(FontWeight(500.))
        .text_color(if enabled {
            color::TEXT
        } else {
            color::TEXT_DIM
        })
        .when(full_width, |el| el.w_full());
    if enabled {
        button = button
            .border_1()
            .border_color(color::BORDER)
            .bg(color::FIELD)
            .hover(|s| s.bg(FIELD_80))
            .on_click(
                cx.listener(move |app, _: &gpui_kit::ClickEvent, _window, cx| on_click(app, cx)),
            );
    } else {
        button = button.opacity(0.35);
    }
    if let Some(data) = icon {
        button = button.child(
            Icon::default()
                .data(icons::with_stroke(data, STROKE_ICON))
                .size(px(ICON_SM))
                .text_color(if enabled {
                    color::TEXT
                } else {
                    color::TEXT_DIM
                }),
        );
    }
    button.child(
        div()
            .overflow_hidden()
            .text_ellipsis()
            .whitespace_nowrap()
            .child(label),
    )
}

/// A 28px action-menu row: icon, full label and a muted right-aligned shortcut.
pub(super) fn overflow_menu_row(
    id: &'static str,
    label: String,
    icon: &'static [u8],
    shortcut: Option<&'static str>,
    enabled: bool,
    cx: &Context<crate::app::App>,
    on_click: impl Fn(&mut crate::app::App, &mut Context<crate::app::App>) + 'static,
) -> impl IntoElement {
    let mut row = div()
        .id(id)
        .test_support()
        .w_full()
        .h(px(28.0))
        .h_flex()
        .items_center()
        .gap(px(GAP))
        .px(px(12.0))
        .rounded(px(RADIUS_SM))
        .text_size(px(TEXT_SM))
        .text_color(if enabled {
            color::TEXT
        } else {
            color::TEXT_DIM
        })
        .child(
            Icon::default()
                .data(icons::with_stroke(icon, STROKE_ICON))
                .size(px(ICON_MD))
                .text_color(color::TEXT_DIM),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .overflow_hidden()
                .text_ellipsis()
                .whitespace_nowrap()
                .child(label),
        )
        .when_some(shortcut, |el, shortcut| {
            el.child(
                div()
                    .flex_shrink_0()
                    .text_size(px(TEXT_XS))
                    .text_color(color::TEXT_DIM)
                    .child(shortcut),
            )
        });
    if enabled {
        row = row
            .hover(|s| s.bg(ui::MENU_ROW_HOVER_FILL))
            .active(|s| s.bg(ui::PRESS_FILL))
            .on_click(
                cx.listener(move |app, _: &gpui_kit::ClickEvent, _window, cx| on_click(app, cx)),
            );
    } else {
        row = row.opacity(0.35);
    }
    row
}

pub(super) struct OverflowToggleRow {
    pub id: &'static str,
    pub label: String,
    pub icon: &'static [u8],
    pub shortcut: Option<&'static str>,
    pub enabled: bool,
    pub active: bool,
}

pub(super) fn overflow_menu_toggle_row(
    spec: OverflowToggleRow,
    cx: &Context<crate::app::App>,
    on_click: impl Fn(&mut crate::app::App, &mut Context<crate::app::App>) + 'static,
) -> impl IntoElement {
    let OverflowToggleRow {
        id,
        label,
        icon,
        shortcut,
        enabled,
        active,
    } = spec;
    let lit = enabled && active;
    let mut row = div()
        .id(id)
        .test_support()
        .aria_selected(lit)
        .w_full()
        .h(px(28.0))
        .h_flex()
        .items_center()
        .gap(px(GAP))
        .px(px(12.0))
        .rounded(px(RADIUS_SM))
        .text_size(px(TEXT_SM))
        .when(lit, |el| {
            el.bg(color::ACCENT_15)
                .border_1()
                .border_color(color::ACCENT.opacity(0.45))
                .text_color(color::ACCENT)
        })
        .when(!lit, |el| {
            el.text_color(if enabled {
                color::TEXT
            } else {
                color::TEXT_DIM
            })
        })
        .child(
            Icon::default()
                .data(icons::with_stroke(icon, STROKE_ICON))
                .size(px(ICON_MD))
                .text_color(if lit { color::ACCENT } else { color::TEXT_DIM }),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .overflow_hidden()
                .text_ellipsis()
                .whitespace_nowrap()
                .child(label),
        )
        .when_some(shortcut, |el, shortcut| {
            el.child(
                div()
                    .flex_shrink_0()
                    .text_size(px(TEXT_XS))
                    .text_color(if lit { color::ACCENT } else { color::TEXT_DIM })
                    .child(shortcut),
            )
        });
    if enabled {
        row = row
            .hover(move |s| {
                if lit {
                    s.bg(color::ACCENT_15)
                } else {
                    s.bg(ui::MENU_ROW_HOVER_FILL)
                }
            })
            .active(|s| s.bg(ui::PRESS_FILL))
            .on_click(
                cx.listener(move |app, _: &gpui_kit::ClickEvent, _window, cx| on_click(app, cx)),
            );
    } else {
        row = row.opacity(0.35);
    }
    row
}

/// The overflow panel's 1px section divider, in the divider colour.
pub(super) fn overflow_divider() -> Div {
    div().w_full().h(px(1.0)).my(px(4.0)).bg(color::DIVIDER)
}

/// The eraser's full-strength helper: hardness, strength and flow to 100 %.
pub(super) fn hard100_button(
    id: &'static str,
    label: &'static str,
    cx: &Context<crate::app::App>,
) -> impl IntoElement {
    div()
        .id(id)
        .test_support()
        .h(px(CTRL_H))
        .flex_shrink_0()
        .h_flex()
        .items_center()
        .justify_center()
        .rounded(px(RADIUS))
        .border_1()
        .border_color(color::BORDER)
        .bg(FIELD_40)
        .px(px(4.0))
        .text_size(px(TEXT_SM))
        .font_weight(FontWeight(600.))
        .text_color(color::TEXT_DIM)
        .hover(|s| s.bg(color::FIELD).text_color(color::WHITE))
        .child(label)
        .on_click(
            cx.listener(move |app, _: &gpui_kit::ClickEvent, _window, cx| {
                app.eraser_full_strength(cx);
            }),
        )
}
