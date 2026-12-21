//! The Rename dialog: the live buffer, Enter to commit and Escape to cancel.
use rust_i18n::t;

use super::*;

/// The rename prompt shows the live buffer; Enter commits, Escape cancels.
pub(super) fn rename_body(
    state: &Entity<AppState>,
    cx: &gpui_kit::Context<crate::app::App>,
) -> Div {
    let content = state
        .read(cx)
        .rename_layer
        .as_ref()
        .map(|session| session.content.clone())
        .unwrap_or_default();
    // The prompt's one text field carries its own handle, so Tab lands on it.
    let field_focus = state.read(cx).focus.rename_field.clone();
    v_flex()
        .p(px(16.0))
        .gap(px(8.0))
        .w_full()
        .child(chrome::tabbable_field(
            div()
                .id("rename-value")
                .test_support()
                .h(px(28.0))
                .px(px(8.0))
                .flex()
                .items_center()
                .rounded(px(4.0))
                .border_1()
                .border_color(color::BORDER)
                .shadow(ui::outline_cue(true))
                .bg(color::FIELD)
                .text_size(px(12.0))
                .text_color(color::TEXT)
                .aria_label(String::from(t!("layers.renameLayer")).to_string())
                .child(format!("{content}|")),
            &field_focus,
        ))
        .child(
            div()
                .text_size(px(10.0))
                .text_color(color::TEXT_DIM)
                .child("Enter to rename, Escape to cancel.".to_string()), // i18n-exempt: native-only copy; no catalogue equivalent
        )
}
