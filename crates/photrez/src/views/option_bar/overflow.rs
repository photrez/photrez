use super::*;
use gpui_kit::component::Sizable;
use gpui_kit::component::button::{Button, ButtonCustomVariant, ButtonVariants};
use rust_i18n::t;

/// The overflow trigger: a ghost 24px icon button in the pinned right zone.
pub(super) fn more_dropdown_button(cx: &Context<crate::app::App>) -> Button {
    Button::new("opt-more")
        .xsmall()
        .custom(
            ButtonCustomVariant::new(cx)
                .color(hsla(0.0, 0.0, 0.0, 0.0))
                .foreground(color::TEXT_DIM)
                .hover(color::WHITE_5)
                .active(color::WHITE_10),
        )
        .w(px(BTN))
        .h(px(BTN))
        .rounded(px(RADIUS_SM))
        .child(
            div()
                .size(px(ICON_LG))
                .text_color(color::TEXT_DIM)
                .hover(|style| style.text_color(color::TEXT))
                .child(Icon::default().data(icons::MORE).size(px(ICON_LG))),
        )
        .accessibility_label(String::from(t!("tools.options.moreOptions")))
        .tooltip(String::from(t!("tools.options.moreOptions")))
}

/// The field background at 30% opacity: the tint of the overflow group
/// rows; it composites to the census pixel over [`color::PANEL`].
const FIELD_30: Hsla = Hsla {
    h: color::FIELD.h,
    s: color::FIELD.s,
    l: color::FIELD.l,
    a: 0.30,
};

/// The overflow dropdown: a trigger that toggles the bar-wide overflow
/// state and, while open, the panel painted under it. The trigger mounts as
/// the row's trailing in-flow child; the row clips its own overflow, so at
/// every width the trigger sits inside the canvas column at the bar's right
/// edge and stays reachable. The panel goes through `gpui_kit::deferred` +
/// [`SelectPanelSurface`], the shape every working option-bar dropdown uses:
/// the deferred pass paints it after the canvas, so its `occlude()` removes
/// the canvas hitbox from the dispatch path and a row press cannot also
/// start a canvas gesture; and the surface publishes the panel rect, which is
/// what tells a click-away from an inside-panel click.
pub(super) fn more_dropdown_overflow(
    open: bool,
    state: &gpui_kit::Entity<AppState>,
    cx: &Context<crate::app::App>,
    panel_body: impl IntoElement,
) -> Div {
    let trigger = more_dropdown_button(cx).on_click(
        cx.listener(|app, _: &gpui_kit::ClickEvent, window, cx| app.toggle_more_menu(window, cx)),
    );
    // The panel opens leftward only while it fits inside the window.
    let trigger_bounds = state.read(cx).bounds.more_trigger.clone();
    let window_w = state.read(cx).bounds.window_width.get();
    let anchor_right = window_w > 0.0
        && trigger_bounds.get().is_some_and(|trigger| {
            f32::from(trigger.origin.x + trigger.size.width) + 150.0 > window_w
        });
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
            .min_w(px(150.0))
            .flex()
            .flex_col()
            .gap(px(PILL_PX))
            .rounded(px(6.0))
            .border_1()
            .border_color(color::BORDER)
            .bg(color::PANEL)
            .p(px(PILL_PX))
            .occlude()
            .shadow(vec![
                BoxShadow::new(px(0.), px(6.), SHADOW_XS).blur_radius(px(18.)),
            ])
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

/// One overflow group row: a 30% field container with a field border
/// around the icon buttons.
pub(super) fn overflow_group_row() -> Div {
    h_flex()
        .items_center()
        .gap(px(PILL_PX))
        .p(px(FIELD_PX))
        .rounded(px(RADIUS))
        .border_1()
        .border_color(color::BORDER)
        .bg(FIELD_30)
}

/// A borderless icon button inside an overflow group row (16px icon, 3px
/// radius, 2px padding). Disabled rows ignore pointer events: no cursor,
/// no click.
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
        .h_flex()
        .p(px(2.0))
        .items_center()
        .justify_center()
        .rounded(px(RADIUS_SM))
        .text_color(color::TEXT_DIM)
        .child(
            Icon::default()
                .data(icons::with_stroke(icon, STROKE_ICON))
                .size(px(ICON_LG))
                .text_color(color::TEXT_DIM),
        );
    if enabled {
        button = button.hover(|s| s.text_color(color::WHITE)).on_click(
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

/// The overflow panel's 1px section divider, in the divider colour.
pub(super) fn overflow_divider() -> Div {
    div().w_full().h(px(1.0)).my(px(4.0)).bg(color::DIVIDER)
}

/// The eraser's full-strength helper (labelled `Hard 100`):
/// hardness, strength and flow all to 100 % and the preset cleared.
pub(super) fn hard100_button(id: &'static str, cx: &Context<crate::app::App>) -> impl IntoElement {
    div()
        .id(id)
        .test_support()
        .h(px(CTRL_H))
        .flex_shrink_0()
        .h_flex()
        .items_center()
        .rounded(px(RADIUS))
        .border_1()
        .border_color(color::BORDER)
        .bg(FIELD_40)
        .px(px(PILL_PX))
        .text_size(px(TEXT_SM))
        .font_weight(FontWeight(600.))
        .text_color(color::TEXT_DIM)
        .hover(|s| s.bg(color::FIELD).text_color(color::WHITE))
        .child("Hard 100") // i18n-exempt: fixed control label, not in catalog
        .on_click(
            cx.listener(move |app, _: &gpui_kit::ClickEvent, _window, cx| {
                app.eraser_full_strength(cx);
            }),
        )
}
