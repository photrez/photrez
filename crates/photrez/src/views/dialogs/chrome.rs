use gpui_kit::base::{h_flex, v_flex};
use gpui_kit::component::Icon;
use gpui_kit::prelude::*;
use gpui_kit::{Div, FocusHandle, FontWeight, Hsla, Stateful, TestSupportExt, div, hsla, px};

use super::drag;
use crate::components::ui;
use crate::icons;
use crate::tokens::color;

use super::{
    ACTIONS_H, BAR_PX, BODY_PX, BODY_PY, BTN_H, BTN_MIN_W, BTN_R, BTN_TEXT, CLOSE_BOX, CLOSE_ICON,
    FOOTER_FILL, GAP_2, SHELL_R, TITLE_TEXT, TITLEBAR_H,
};
pub(super) fn dialog_shell_auto_actions(
    title: &str,
    w: f32,
    body: Div,
    buttons: Vec<gpui_kit::AnyElement>,
    close: impl IntoElement,
    cx_title: Option<(&gpui_kit::Context<crate::app::App>, crate::state::DialogId)>,
) -> impl IntoElement {
    dialog_frame(title, w, None, body, buttons, close, cx_title)
}

pub(super) fn dialog_shell_with_actions_live(
    title: &str,
    w: f32,
    h: f32,
    body: Div,
    buttons: Vec<gpui_kit::AnyElement>,
    close: impl IntoElement,
    cx_title: Option<(&gpui_kit::Context<crate::app::App>, crate::state::DialogId)>,
) -> impl IntoElement {
    dialog_frame(title, w, Some(h), body, buttons, close, cx_title)
}

fn dialog_frame(
    title: &str,
    w: f32,
    h: Option<f32>,
    body: Div,
    buttons: Vec<gpui_kit::AnyElement>,
    close: impl IntoElement,
    cx_title: Option<(&gpui_kit::Context<crate::app::App>, crate::state::DialogId)>,
) -> impl IntoElement {
    let shell = v_flex()
        .id("dialog-shell")
        .w(px(w))
        .rounded(px(SHELL_R))
        .border_1()
        .border_color(ui::DIALOG_BORDER)
        .bg(color::PANEL)
        .on_mouse_down(
            gpui_kit::MouseButton::Left,
            |_, _, cx: &mut gpui_kit::App| cx.stop_propagation(),
        )
        .overflow_hidden()
        .shadow(ui::shadow_dialog());
    let (shell, body) = match h {
        Some(h) => (
            shell.h(px(h)),
            div()
                .w_full()
                .h(px(h - TITLEBAR_H - ACTIONS_H))
                .overflow_hidden()
                .px(px(BODY_PX))
                .py(px(BODY_PY))
                .child(body),
        ),
        None => (
            shell,
            div().w_full().px(px(BODY_PX)).py(px(BODY_PY)).child(body),
        ),
    };
    // A bubbling click anywhere in the dialog closes any open dialog selector.
    let body = body.id("dialog-body");
    let shell = match cx_title {
        Some((cx, _)) => {
            shell.on_click(cx.listener(|app, _: &gpui_kit::ClickEvent, _window, cx| {
                let open = {
                    let state = app.state.read(cx);
                    state.export_format_open
                        || state.print.paper_open
                        || state.print.unit_open
                        || state.print.printer_open
                        || state.open_select.is_some()
                };
                if open {
                    app.state
                        .update(cx, |state, _| state.clear_dialog_transient_selectors());
                    cx.notify();
                }
            }))
        }
        None => shell,
    };
    shell
        .child(titlebar_with(title, close, cx_title))
        .child(body)
        .child(actions(buttons))
}

pub(super) fn titlebar_live(
    title: &str,
    cx_title: Option<(&gpui_kit::Context<crate::app::App>, crate::state::DialogId)>,
    close: impl IntoElement,
) -> impl IntoElement {
    titlebar_with(title, close, cx_title)
}

/// The shared drag handle: a live dialog grabs the titlebar, a static preview stays inert.
fn titlebar_with(
    title: &str,
    close: impl IntoElement,
    cx_title: Option<(&gpui_kit::Context<crate::app::App>, crate::state::DialogId)>,
) -> impl IntoElement {
    let drag = cx_title.map(|(cx, dialog)| {
        cx.listener(move |_app, event: &gpui_kit::MouseDownEvent, _window, cx| {
            if event.click_count == 2 {
                if drag::reset_offset(dialog) {
                    cx.notify();
                }
            } else {
                drag::start_drag(dialog, event.position);
            }
        })
    });
    let titlebar = h_flex()
        .id("dialog-drag-handle")
        .test_support()
        .w_full()
        .h(px(TITLEBAR_H))
        .flex_shrink_0()
        .items_center()
        .justify_between()
        .px(px(BAR_PX))
        .border_b_1()
        .border_color(color::DIVIDER)
        .bg(color::TOPBAR)
        .child(
            h_flex().items_center().gap(px(GAP_2)).min_w(px(0.0)).child(
                div()
                    .text_size(px(TITLE_TEXT))
                    .font_family(ui::FONT_UI)
                    .font_weight(FontWeight(600.))
                    .text_color(color::TEXT)
                    .child(title.to_string()),
            ),
        );
    let titlebar = match drag {
        Some(listener) => titlebar.on_mouse_down(gpui_kit::MouseButton::Left, listener),
        None => titlebar,
    };
    titlebar.child(close)
}

/// Inert close affordance: the 26px box is the whole hit area, not just the 14px glyph; `dialog_close_button` adds dismissal.
fn close_box() -> Stateful<Div> {
    div()
        .id("dialog-close")
        .w(px(CLOSE_BOX))
        .h(px(CLOSE_BOX))
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .rounded(px(4.0))
        .hover(|s| s.bg(ui::HOVER_FILL))
        .active(|s| s.bg(ui::PRESS_FILL))
        .child(
            Icon::default()
                .data(icons::X)
                .size(px(CLOSE_ICON))
                .text_color(color::ICON),
        )
}

pub(super) fn dialog_close_button(
    listener: impl Fn(&gpui_kit::ClickEvent, &mut gpui_kit::Window, &mut gpui_kit::App) + 'static,
) -> impl IntoElement {
    close_box().test_support().on_click(listener)
}

fn actions(buttons: Vec<gpui_kit::AnyElement>) -> Div {
    h_flex()
        .w_full()
        .min_h(px(ACTIONS_H))
        .flex_shrink_0()
        .items_center()
        .justify_end()
        .gap(px(GAP_2))
        .px(px(BAR_PX))
        .py(px(8.0))
        .border_t_1()
        .border_color(color::DIVIDER)
        .bg(FOOTER_FILL)
        .children(buttons)
}

/// `primary` inverts the palette to black text at 90%, so the text colour is a literal, not a token.
pub(super) fn dialog_button(label: &str, primary: bool) -> Div {
    let (border, fill, hover, weight, text) = if primary {
        (
            color::ACCENT,
            color::ACCENT,
            hsla(
                color::ACCENT.h,
                color::ACCENT.s,
                color::ACCENT.l + 0.05,
                1.0,
            ),
            FontWeight(600.),
            Hsla {
                h: 0.0,
                s: 0.0,
                l: 0.0,
                a: 0.9,
            },
        )
    } else {
        (
            color::FIELD_BORDER,
            color::FIELD,
            ui::BUTTON_SECONDARY_HOVER,
            FontWeight(500.),
            color::TEXT,
        )
    };
    div()
        .h(px(BTN_H))
        .min_w(px(BTN_MIN_W))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(BTN_R))
        .border_1()
        .border_color(border)
        .bg(fill)
        .hover(move |s| s.bg(hover))
        .px(px(BAR_PX))
        .child(
            div()
                .text_size(px(BTN_TEXT))
                .font_family(ui::FONT_UI)
                .font_weight(weight)
                .text_color(text)
                .child(label.to_string()),
        )
}

pub(super) fn dialog_action_button(
    label: &str,
    primary: bool,
    id: &'static str,
    listener: impl Fn(&gpui_kit::ClickEvent, &mut gpui_kit::Window, &mut gpui_kit::App) + 'static,
) -> impl IntoElement {
    let active_fill = if primary {
        hsla(
            color::ACCENT.h,
            color::ACCENT.s,
            (color::ACCENT.l - 0.04).max(0.0),
            1.0,
        )
    } else {
        ui::BUTTON_SECONDARY_ACTIVE
    };
    dialog_button(label, primary)
        .id(id)
        .test_support()
        .active(move |s| s.bg(active_fill))
        .on_click(listener)
}

/// A real tab stop: the handle carries the flag, so the app reads focus instead of cycling a session index.
pub(super) fn tabbable_field<E>(field: E, focus: &Option<FocusHandle>) -> E
where
    E: InteractiveElement + StatefulInteractiveElement,
{
    let Some(handle) = focus.as_ref() else {
        return field;
    };
    ui::tabbable_focus(field, handle)
}
