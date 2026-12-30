//! Dialog chrome for [`render_dialog`]: centred shell, transparent backdrop,
//! focus trap and Escape routing. Known gaps: unwired button focus/fade-in,
//! non-modal colour picker, and subpixel colour loss on SVG icons.

use gpui_kit::base::{FocusTrapElement, h_flex, v_flex};
use gpui_kit::component::Icon;
#[cfg(feature = "agent-bridge")]
use gpui_kit::component::button::Button;
use gpui_kit::prelude::*;
use gpui_kit::{AnimationExt, Div, Entity, FontWeight, Hsla, TestSupportExt, div, hsla, px};

use super::title_bar;
#[allow(unused_imports)]
use crate::components::ui;
use crate::i18n::{t, t_args};
use crate::icons;
use crate::state::{AppState, DialogId};
use crate::tokens::color;
use crate::units::DimensionUnit;

const TITLEBAR_H: f32 = 36.0;

/// 44px min-height plus the 1px top border; measured in `dialog-about.png` at y=249..294.
const ACTIONS_H: f32 = 45.0;

const SHELL_R: f32 = 8.0;

/// Named here because `ui.rs` keeps RADIUS private to the panel primitives.
const R4: f32 = 4.0;
const R6: f32 = 6.0;
const BTN_R: f32 = 4.0;

const BAR_PX: f32 = 12.0;
const BODY_PX: f32 = 20.0;
const BODY_PY: f32 = 20.0;

const BTN_H: f32 = 28.0;
const BTN_MIN_W: f32 = 64.0;

const CLOSE_BOX: f32 = 26.0;
const CLOSE_ICON: f32 = 14.0;

const TITLE_TEXT: f32 = 13.0;
const BTN_TEXT: f32 = 11.0;

const GAP_2: f32 = 8.0;

/// TOPBAR at 65% over PANEL: 0.65*20 + 0.35*30 = 23.5, the footer tone the scan reads.
const FOOTER_FILL: Hsla = Hsla {
    h: 0.0,
    s: 0.0,
    l: 0.0784,
    a: 0.65,
};

/// Agent-consent overlay: a modal prompt before access, a non-modal Revoke control after.
#[cfg(feature = "agent-bridge")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ConsentControls {
    Prompt,
    Revoke,
}

#[cfg(feature = "agent-bridge")]
fn consent_controls(granted: bool) -> ConsentControls {
    if granted {
        ConsentControls::Revoke
    } else {
        ConsentControls::Prompt
    }
}

/// A real keyboard target: `Button` carries focus and Enter/Space, and the label names it for assistive tech.
#[cfg(feature = "agent-bridge")]
fn consent_button(id: &'static str, label: &str, primary: bool) -> Button {
    Button::new(id)
        .h(px(BTN_H))
        .min_w(px(BTN_MIN_W))
        .px(px(BAR_PX))
        .rounded(px(BTN_R))
        .border_1()
        .border_color(if primary {
            color::ACCENT
        } else {
            color::FIELD_BORDER
        })
        .bg(if primary { color::ACCENT } else { color::FIELD })
        .text_color(if primary { color::BG } else { color::TEXT })
        .label(label)
        .accessibility_label(label.to_owned())
}

#[cfg(not(feature = "agent-bridge"))]
pub fn bridge_granted_bar(_cx: &gpui_kit::Context<crate::app::App>) -> impl IntoElement {
    div()
}
/// Non-modal Revoke control that stays mounted after the consent dialog closes.
#[cfg(feature = "agent-bridge")]
pub fn bridge_granted_bar(cx: &gpui_kit::Context<crate::app::App>) -> impl IntoElement {
    div()
        .id("bridge-granted-bar")
        .occlude()
        .test_support()
        .absolute()
        .bottom(px(16.0))
        .left(px(16.0))
        .px(px(12.0))
        .py(px(8.0))
        .rounded(px(R6))
        .border_1()
        .border_color(ui::DIALOG_BORDER)
        .bg(color::PANEL)
        .shadow(ui::shadow_popover())
        .child(
            h_flex()
                .items_center()
                .gap(px(12.0))
                .child(
                    div()
                        .font_family(ui::FONT_UI)
                        .text_size(px(12.0))
                        .text_color(color::TEXT)
                        .child(t("dialogs.agentConsent.granted")),
                )
                .child(
                    consent_button("bridge-revoke", &t("dialogs.agentConsent.revoke"), false)
                        .on_click(cx.listener(|app, _: &gpui_kit::ClickEvent, _window, cx| {
                            cx.stop_propagation();
                            app.revoke_bridge(cx);
                        }))
                        .into_any_element(),
                ),
        )
}

fn dialog_frame(id: &'static str, shell: impl IntoElement) -> gpui_kit::AnyElement {
    div().id(id).test_support().child(shell).into_any_element()
}

fn close_button(
    cx: &gpui_kit::Context<crate::app::App>,
    cancel: fn(&mut crate::app::App, &mut Context<crate::app::App>),
) -> impl IntoElement {
    dialog_close_button(
        cx.listener(move |app, _: &gpui_kit::ClickEvent, _window, cx| {
            cx.stop_propagation();
            cancel(app, cx);
        }),
    )
}

/// Dialogs whose Escape has no field-specific handler and goes to the chrome.
fn chrome_escape_dialog(dialog: DialogId) -> bool {
    let chrome_only = matches!(
        dialog,
        DialogId::Settings
            | DialogId::About
            | DialogId::Export
            | DialogId::SaveFlattenConfirm
            | DialogId::SaveQuality
            | DialogId::PaintAdjustmentPrompt
            | DialogId::RasterizeLayerPrompt
            | DialogId::Print
            | DialogId::Recovery
    );
    #[cfg(feature = "agent-bridge")]
    let chrome_only = chrome_only || dialog == DialogId::AgentConsent;
    chrome_only
}

/// Draws the dialog centred over a transparent overlay that ignores outside clicks.
#[allow(clippy::too_many_arguments)]
pub fn render_dialog(
    state: &Entity<AppState>,
    dialog: DialogId,
    document_size: Option<(u32, u32)>,
    resize_focus: &gpui_kit::FocusHandle,
    new_document_focus: &gpui_kit::FocusHandle,
    dialog_focus: &gpui_kit::FocusHandle,
    bridge_granted: bool,
    window: &mut gpui_kit::Window,
    cx: &gpui_kit::Context<crate::app::App>,
) -> impl IntoElement {
    #[cfg(not(feature = "agent-bridge"))]
    let _ = bridge_granted;
    let framed = match dialog {
        DialogId::DirtyClose => dirty_close_shell(state, dialog, cx).into_any_element(),
        DialogId::NewDocument => {
            dialog_frame("dialog-new-document", new_document_shell(state, dialog, cx))
        }
        DialogId::ResizeCanvas => {
            let close = close_button(cx, crate::app::App::cancel_resize_canvas);
            dialog_frame(
                "dialog-resize-canvas",
                chrome::dialog_shell_auto_actions(
                    &t("dialogs.resizeCanvas.title"),
                    360.0,
                    resize_canvas_body(state, cx),
                    vec![
                        dialog_action_button(
                            &t("common.cancel"),
                            false,
                            "resize-cancel",
                            cx.listener(|app, _: &gpui_kit::ClickEvent, _window, cx| {
                                cx.stop_propagation();
                                app.cancel_resize_canvas(cx);
                            }),
                        )
                        .into_any_element(),
                        dialog_action_button(
                            &t("dialogs.resizeCanvas.resize"),
                            true,
                            "resize-confirm",
                            cx.listener(|app, _: &gpui_kit::ClickEvent, _window, cx| {
                                cx.stop_propagation();
                                match app.apply_resize_canvas(cx) {
                                    Ok(()) => app.set_status_error(None, cx),
                                    Err(error) => {
                                        app.set_status_error(Some(format!("Resize: {error}")), cx)
                                    }
                                }
                            }),
                        )
                        .into_any_element(),
                    ],
                    close,
                    Some((cx, dialog)),
                ),
            )
        }
        DialogId::Print => print::render(state, document_size, cx),
        DialogId::Export => {
            let (exporting, done) = {
                let s = state.read(cx);
                (s.export_in_progress, s.export_done_name.is_some())
            };
            let cancel_label = if done {
                t("common.close")
            } else {
                t("common.cancel")
            };
            let cancel = dialog_action_button(
                &cancel_label,
                false,
                "export-cancel",
                cx.listener(|app, _: &gpui_kit::ClickEvent, _window, cx| {
                    cx.stop_propagation();
                    app.close_active_dialog(cx);
                }),
            )
            .into_any_element();
            let mut actions = vec![cancel];
            if !done {
                let confirm_label = if exporting {
                    t("dialogs.export.exporting")
                } else {
                    t("dialogs.export.exportBtn")
                };
                let confirm = dialog_action_button(
                    &confirm_label,
                    true,
                    "export-confirm",
                    cx.listener(|app, _: &gpui_kit::ClickEvent, _window, cx| {
                        cx.stop_propagation();
                        app.export_now(cx);
                    }),
                )
                .into_any_element();
                actions.push(confirm);
            }
            let close = close_button(cx, crate::app::App::close_active_dialog);
            dialog_frame(
                "dialog-export",
                chrome::dialog_shell_auto_actions(
                    &t("dialogs.export.title"),
                    360.0,
                    export_body(state, document_size, cx),
                    actions,
                    close,
                    Some((cx, dialog)),
                ),
            )
        }
        DialogId::SaveFlattenConfirm => {
            let format_label = state
                .read(cx)
                .save_flatten
                .as_ref()
                .map(|flatten| flatten.format.label())
                .unwrap_or("Image");
            let title = format!("Save as {format_label}?");
            let confirm_label = format!("Save as {format_label}");
            let cancel = dialog_action_button(
                &t("common.cancel"),
                false,
                "save-flatten-cancel",
                cx.listener(|app, _: &gpui_kit::ClickEvent, _window, cx| {
                    cx.stop_propagation();
                    app.cancel_save_flatten(cx);
                }),
            )
            .into_any_element();
            let confirm = dialog_action_button(
                &confirm_label,
                true,
                "save-flatten-confirm",
                cx.listener(|app, _: &gpui_kit::ClickEvent, _window, cx| {
                    cx.stop_propagation();
                    app.confirm_save_flatten(cx);
                }),
            )
            .into_any_element();
            let close = close_button(cx, crate::app::App::cancel_save_flatten);
            dialog_frame(
                "dialog-save-flatten",
                chrome::dialog_shell_auto_actions(
                    &title,
                    400.0,
                    export::save_flatten_body(state, cx),
                    vec![cancel, confirm],
                    close,
                    Some((cx, dialog)),
                ),
            )
        }
        DialogId::PaintAdjustmentPrompt => {
            let body = v_flex().px(px(BODY_PX)).py(px(BODY_PY)).child(
                div()
                    .text_size(px(12.0))
                    .text_color(color::TEXT_DIM)
                    .child(t("dialogs.paintAdjustment.message")),
            );
            let cancel = dialog_action_button(
                &t("common.cancel"),
                false,
                "paint-adj-cancel",
                cx.listener(|app, _: &gpui_kit::ClickEvent, _window, cx| {
                    cx.stop_propagation();
                    app.close_active_dialog(cx);
                }),
            )
            .into_any_element();
            let paint_as_is = dialog_action_button(
                &t("dialogs.paintAdjustment.paintAsIs"),
                false,
                "paint-adj-as-is",
                cx.listener(|app, _: &gpui_kit::ClickEvent, _window, cx| {
                    cx.stop_propagation();
                    app.confirm_paint_adjustment_as_is(cx);
                }),
            )
            .into_any_element();
            let apply = dialog_action_button(
                &t("dialogs.paintAdjustment.applyAndPaint"),
                true,
                "paint-adj-apply",
                cx.listener(|app, _: &gpui_kit::ClickEvent, _window, cx| {
                    cx.stop_propagation();
                    app.confirm_paint_adjustment_apply(cx);
                }),
            )
            .into_any_element();
            let close = close_button(cx, crate::app::App::close_active_dialog);
            dialog_frame(
                "dialog-paint-adjustment",
                chrome::dialog_shell_auto_actions(
                    &t("dialogs.paintAdjustment.title"),
                    420.0,
                    body,
                    vec![cancel, paint_as_is, apply],
                    close,
                    Some((cx, dialog)),
                ),
            )
        }
        DialogId::RasterizeLayerPrompt => {
            let is_text = state.read(cx).rasterize_prompt_is_text;
            let title = if is_text {
                t("dialogs.rasterizePrompt.titleText")
            } else {
                t("dialogs.rasterizePrompt.titleShape")
            };
            let message = if is_text {
                t("dialogs.rasterizePrompt.messageText")
            } else {
                t("dialogs.rasterizePrompt.messageShape")
            };
            let body = v_flex().px(px(BODY_PX)).py(px(BODY_PY)).child(
                div()
                    .text_size(px(12.0))
                    .text_color(color::TEXT_DIM)
                    .child(message),
            );
            let cancel = dialog_action_button(
                &t("common.cancel"),
                false,
                "rasterize-prompt-cancel",
                cx.listener(|app, _: &gpui_kit::ClickEvent, _window, cx| {
                    cx.stop_propagation();
                    app.close_active_dialog(cx);
                }),
            )
            .into_any_element();
            let confirm = dialog_action_button(
                &t("dialogs.rasterizePrompt.rasterize"),
                true,
                "rasterize-prompt-confirm",
                cx.listener(|app, _: &gpui_kit::ClickEvent, _window, cx| {
                    cx.stop_propagation();
                    app.confirm_rasterize_prompt(cx);
                }),
            )
            .into_any_element();
            let close = close_button(cx, crate::app::App::close_active_dialog);
            dialog_frame(
                "dialog-rasterize-prompt",
                chrome::dialog_shell_auto_actions(
                    &title,
                    380.0,
                    body,
                    vec![cancel, confirm],
                    close,
                    Some((cx, dialog)),
                ),
            )
        }
        DialogId::SaveQuality => {
            let format_label = state
                .read(cx)
                .save_quality
                .as_ref()
                .map(|q| q.format.label())
                .unwrap_or("JPEG");
            let title = format!("Save {format_label} Quality");
            let cancel = dialog_action_button(
                &t("common.cancel"),
                false,
                "save-quality-cancel",
                cx.listener(|app, _: &gpui_kit::ClickEvent, _window, cx| {
                    cx.stop_propagation();
                    app.cancel_save_quality(cx);
                }),
            )
            .into_any_element();
            let confirm = dialog_action_button(
                &t("menus.items.save"),
                true,
                "save-quality-confirm",
                cx.listener(|app, _: &gpui_kit::ClickEvent, _window, cx| {
                    cx.stop_propagation();
                    app.confirm_save_quality(cx);
                }),
            )
            .into_any_element();
            let close = close_button(cx, crate::app::App::cancel_save_quality);
            dialog_frame(
                "dialog-save-quality",
                chrome::dialog_shell_auto_actions(
                    &title,
                    380.0,
                    export::save_quality_body(state, cx),
                    vec![cancel, confirm],
                    close,
                    Some((cx, dialog)),
                ),
            )
        }
        DialogId::Recovery => {
            let close = close_button(cx, crate::app::App::close_active_dialog);
            dialog_frame(
                "dialog-recovery",
                chrome::dialog_shell_auto_actions(
                    &t("dialogs.recovery.title"),
                    380.0,
                    recovery_body(state, cx),
                    recovery_actions(cx),
                    close,
                    Some((cx, dialog)),
                ),
            )
        }
        #[cfg(feature = "agent-bridge")]
        DialogId::AgentConsent => {
            if consent_controls(bridge_granted) == ConsentControls::Revoke {
                bridge_granted_bar(cx).into_any_element()
            } else {
                let read = consent_button(
                    "bridge-allow-read",
                    &t("dialogs.agentConsent.allowRead"),
                    false,
                )
                .on_click(cx.listener(|app, _: &gpui_kit::ClickEvent, _window, cx| {
                    cx.stop_propagation();
                    app.allow_bridge_read(cx);
                }))
                .into_any_element();
                let write = consent_button(
                    "bridge-allow-write",
                    &t("dialogs.agentConsent.allowWrite"),
                    true,
                )
                .on_click(cx.listener(|app, _: &gpui_kit::ClickEvent, _window, cx| {
                    cx.stop_propagation();
                    app.allow_bridge_write(cx);
                }))
                .into_any_element();
                let deny = consent_button("bridge-deny", &t("dialogs.agentConsent.deny"), false)
                    .on_click(cx.listener(|app, _: &gpui_kit::ClickEvent, _window, cx| {
                        cx.stop_propagation();
                        app.deny_bridge(cx);
                    }))
                    .into_any_element();
                dialog_frame(
                    "dialog-agent-consent",
                    chrome::dialog_shell_auto_actions(
                        &t("dialogs.agentConsent.title"),
                        420.0,
                        v_flex()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .font_family(ui::FONT_UI)
                                    .text_size(px(12.0))
                                    .text_color(color::TEXT)
                                    .child(t("dialogs.agentConsent.request")),
                            )
                            .child(
                                div()
                                    .font_family(ui::FONT_UI)
                                    .text_size(px(11.0))
                                    .text_color(color::TEXT_DIM)
                                    .child(t("dialogs.agentConsent.scope")),
                            ),
                        vec![deny, read, write],
                        close_button(cx, crate::app::App::deny_bridge),
                        Some((cx, dialog)),
                    ),
                )
            }
        }
        DialogId::Settings => {
            let ok = dialog_action_button(
                &t("common.ok"),
                true,
                "settings-ok",
                cx.listener(|app, _: &gpui_kit::ClickEvent, _window, cx| {
                    cx.stop_propagation();
                    app.close_settings(cx);
                }),
            )
            .into_any_element();
            let close = close_button(cx, crate::app::App::close_settings);
            dialog_frame(
                "dialog-settings",
                chrome::dialog_shell_auto_actions(
                    &t("settings.title"),
                    420.0,
                    settings_body_live(state, cx),
                    vec![ok],
                    close,
                    Some((cx, dialog)),
                ),
            )
        }
        DialogId::About => {
            let close = dialog_action_button(
                &t("common.close"),
                false,
                "about-close",
                cx.listener(|app, _: &gpui_kit::ClickEvent, _window, cx| {
                    cx.stop_propagation();
                    app.close_active_dialog(cx);
                    cx.notify();
                }),
            )
            .into_any_element();
            let dismiss = close_button(cx, crate::app::App::close_active_dialog);
            dialog_frame(
                "dialog-about",
                chrome::dialog_shell_auto_actions(
                    &t("dialogs.about.title"),
                    400.0,
                    about_body(state.read(cx).gpu_viewport_active),
                    vec![close],
                    dismiss,
                    Some((cx, dialog)),
                ),
            )
        }
    };
    let viewport = window.viewport_size();
    let (limit_x, limit_y) = drag::offset_limit(viewport);
    let (offset_x, offset_y) = drag::offset(dialog);
    let offset_x = offset_x.clamp(-limit_x, limit_x);
    let offset_y = offset_y.clamp(-limit_y, limit_y);
    let overlay = div()
        .id("dialog-overlay")
        .test_support()
        .absolute()
        .inset(px(0.0))
        .flex()
        .items_center()
        .justify_center()
        .occlude()
        .cursor(gpui_kit::CursorStyle::Arrow)
        // Occluding modals block workspace-root capture, so blur active dialog text fields here.
        .capture_any_mouse_down(
            cx.listener(|app, event: &gpui_kit::MouseDownEvent, window, cx| {
                app.blur_active_inline_text_outside(event.position, window, cx);
            }),
        )
        // Modal curtain: a press on the overlay stops here so no surface under the dialog starts a gesture.
        .on_mouse_down(
            gpui_kit::MouseButton::Left,
            cx.listener(|app, _: &gpui_kit::MouseDownEvent, _, cx| {
                cx.stop_propagation();
                app.state
                    .update(cx, |state, _| state.clear_dialog_transient_selectors());
                cx.notify();
            }),
        )
        .when(dialog == DialogId::ResizeCanvas, |overlay| {
            overlay.track_focus(resize_focus).on_key_down(cx.listener(
                |app, event: &gpui_kit::KeyDownEvent, window, cx| {
                    app.resize_key(event, window, cx);
                },
            ))
        })
        .when(dialog == DialogId::NewDocument, |overlay| {
            overlay
                .track_focus(new_document_focus)
                .on_key_down(
                    cx.listener(|app, event: &gpui_kit::KeyDownEvent, window, cx| {
                        app.new_document_key(event, window, cx);
                    }),
                )
        })
        // Settings, About and chrome-only dialogs route Escape to the key handler.
        .when(chrome_escape_dialog(dialog), |overlay| {
            overlay.track_focus(dialog_focus).on_key_down(cx.listener(
                |app, event: &gpui_kit::KeyDownEvent, _window, cx| {
                    if event.keystroke.key == "escape" {
                        app.dismiss_chrome_dialog(cx);
                    }
                },
            ))
        })
        // Modal: a click outside must not discard the user's decision; only the dialog's own controls dismiss it.
        .on_click(|_, _, _| {})
        .on_mouse_move(
            cx.listener(|_app, event: &gpui_kit::MouseMoveEvent, window, cx| {
                if event.pressed_button != Some(gpui_kit::MouseButton::Left) && drag::end_drag() {
                    cx.notify();
                    return;
                }
                if drag::drag_move(event.position, window.viewport_size()) {
                    cx.notify();
                }
            }),
        )
        .capture_any_mouse_up(
            cx.listener(|_app, _event: &gpui_kit::MouseUpEvent, _window, cx| {
                if drag::end_drag() {
                    cx.notify();
                }
            }),
        )
        // A press on the dialog surface must not bubble out to the backdrop; inner controls stop it themselves.
        // The trap host keeps Tab inside the panel.
        .child(
            div()
                .id("dialog-surface")
                .test_support()
                .left(px(offset_x))
                .top(px(offset_y))
                .on_click(cx.listener(|_, _, _, cx| cx.stop_propagation()))
                .child(match state.read(cx).focus.dialog_trap.clone() {
                    Some(trap) => div()
                        .child(framed)
                        .focus_trap("dialog-trap", &trap)
                        .into_any_element(),
                    None => framed.into_any_element(),
                }),
        );

    if cx.reduce_motion() {
        overlay.into_any_element()
    } else {
        overlay
            .with_animation(
                "dialog-fade-in",
                gpui_kit::Animation::new(std::time::Duration::from_millis(200))
                    .with_easing(gpui_kit::ease_out_quint()),
                |overlay, progress| overlay.opacity(progress),
            )
            .into_any_element()
    }
}

/// Save/Discard/Cancel: Save keeps the save path reachable from the close decision; frame 420x171 at 473,324.
fn dirty_close_shell(
    state: &Entity<AppState>,
    dialog: DialogId,
    cx: &gpui_kit::Context<crate::app::App>,
) -> impl IntoElement {
    let name = state.read(cx).document_name.clone();
    let message = t_args("dialogs.unsavedChanges.message", &[("name", name.as_str())]);
    let body = v_flex().w_full().h_full().child(
        div()
            .text_size(px(12.0))
            .font_family(ui::FONT_UI)
            .line_height(px(18.0))
            .text_color(color::TEXT)
            .child(message),
    );
    let discard = dialog_action_button(
        &t("common.discard"),
        false,
        "dirty-close-discard",
        cx.listener(|app, _, _, cx| app.dirty_close_discard(cx)),
    )
    .into_any_element();
    let cancel = dialog_action_button(
        &t("common.cancel"),
        false,
        "dirty-close-cancel",
        cx.listener(|app, _, _, cx| app.dirty_close_cancel(cx)),
    )
    .into_any_element();
    let save = dialog_action_button(
        &t("menus.items.save"),
        true,
        "dirty-close-save",
        cx.listener(|app, _, _, cx| app.dirty_close_save(cx)),
    )
    .into_any_element();
    let close = dialog_close_button(cx.listener(|app, _, _, cx| {
        cx.stop_propagation();
        app.dirty_close_cancel(cx);
    }));
    div()
        .id("dialog-dirty-close")
        .test_support()
        .child(dialog_shell_with_actions_live(
            &t("dialogs.unsavedChanges.title"),
            420.0,
            171.0,
            body,
            vec![discard, cancel, save],
            close,
            Some((cx, dialog)),
        ))
}

#[cfg(all(test, feature = "agent-bridge"))]
mod consent_tests {
    use super::*;

    #[test]
    fn granting_replaces_the_modal_prompt_with_the_revoke_control() {
        assert_eq!(consent_controls(true), ConsentControls::Revoke);
        assert_eq!(consent_controls(false), ConsentControls::Prompt);
    }
}

mod about;
mod chrome;
pub(crate) mod drag;
#[cfg(test)]
mod consent_button_tests {
    #[test]
    fn consent_prompt_and_actions_use_locale_labels() {
        let source = include_str!("dialogs.rs")
            .split("#[cfg(test)]")
            .next()
            .expect("production source before tests");
        for (id, key) in [
            ("bridge-revoke", "dialogs.agentConsent.revoke"),
            ("bridge-deny", "dialogs.agentConsent.deny"),
            ("bridge-allow-read", "dialogs.agentConsent.allowRead"),
            ("bridge-allow-write", "dialogs.agentConsent.allowWrite"),
        ] {
            assert!(source.contains(id), "missing consent action {id}");
            assert!(source.contains(key), "missing locale key {key}");
        }
        assert!(source.contains(".accessibility_label(label.to_owned())"));
        for key in [
            "dialogs.agentConsent.title",
            "dialogs.agentConsent.request",
            "dialogs.agentConsent.scope",
            "dialogs.agentConsent.granted",
        ] {
            assert!(source.contains(key), "missing locale key {key}");
        }
        assert!(source.contains("app.revoke_bridge(cx)"));
        assert!(source.contains("app.deny_bridge(cx)"));
        assert!(source.contains("app.allow_bridge_read(cx)"));
        assert!(source.contains("app.allow_bridge_write(cx)"));

        let keys = [
            "dialogs.agentConsent.title",
            "dialogs.agentConsent.request",
            "dialogs.agentConsent.scope",
            "dialogs.agentConsent.granted",
            "dialogs.agentConsent.allowRead",
            "dialogs.agentConsent.allowWrite",
            "dialogs.agentConsent.deny",
            "dialogs.agentConsent.revoke",
        ];
        let en = crate::i18n::catalog_snapshot::load(crate::i18n::Locale::En).entries;
        for locale in [
            crate::i18n::Locale::En,
            crate::i18n::Locale::Id,
            crate::i18n::Locale::Bjn,
        ] {
            // The snapshot loader reads one locale: a missing entry stays missing, with no English fallback.
            let entries = crate::i18n::catalog_snapshot::load(locale).entries;
            for key in keys {
                let label = entries
                    .get(key)
                    .unwrap_or_else(|| panic!("{key} is absent from the {locale:?} catalog"));
                assert!(
                    !label.trim().is_empty() && *label != key,
                    "missing {key} for {locale:?}"
                );
                if locale != crate::i18n::Locale::En {
                    assert_ne!(
                        label, &en[key],
                        "{key} is still English in the {locale:?} catalog"
                    );
                }
            }
        }
    }
}

mod export;
mod new_document;
pub(crate) mod print;
mod recovery;
mod resize;
mod settings;
#[cfg(test)]
mod tests;

use about::about_body;
#[cfg(test)]
use about::{ABOUT_LINK_GITHUB, ABOUT_LINK_WEBSITE, ABOUT_SPEC_LABELS, about_version};
use chrome::{dialog_action_button, dialog_close_button, dialog_shell_with_actions_live};
use export::export_body;
use new_document::new_document_shell;
use recovery::{recovery_actions, recovery_body};
use resize::resize_canvas_body;
#[cfg(test)]
use resize::resize_pill_colours;
use settings::settings_body_live;
