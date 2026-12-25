//! Settings dialog body: interface and performance controls plus the live
//! memory readout. Each dropdown routes through the shell's shared selector
//! host, and the shell applies the choice when the panel closes.

use gpui_kit::base::{h_flex, v_flex};
use gpui_kit::component::Icon;
use gpui_kit::component::button::Button;
use gpui_kit::prelude::*;
use gpui_kit::{Div, Entity, FontWeight, TestSupportExt, div, px};

use crate::components::ui;
use crate::i18n::{self, t};
use crate::icons;
use crate::services::memory;
use crate::state::{AppState, PerformanceSnapshot};
use crate::tokens::color;

const FIELD_H: f32 = 28.0;
const CONTROL_W: f32 = 196.0;
const TRIGGER_GAP: f32 = 4.0;

pub(crate) fn settings_body_live(
    state: &Entity<AppState>,
    cx: &gpui_kit::Context<crate::app::App>,
) -> Div {
    let performance = state.read(cx).performance;
    v_flex()
        .gap(px(8.0))
        .w_full()
        .child(section_label(t("settings.interface").to_uppercase()))
        .child(language_row(state, cx))
        .child(
            section_label(t("settings.performance").to_uppercase())
                .mt(px(8.0))
                .pt(px(10.0))
                .border_t_1()
                .border_color(color::DIVIDER),
        )
        .child(dropdown_row(
            state,
            "settings-gpu",
            t("settings.viewportRenderer"),
            viewport_value(performance),
            vec![t("settings.viewportAuto"), t("settings.viewportCpu")],
            if performance.gpu_auto { 0 } else { 1 },
            cx,
        ))
        .child(dropdown_row(
            state,
            "settings-memory",
            t("settings.memoryLimit"),
            memory_value(performance),
            memory_options(),
            memory_index(performance.memory_limit_mb),
            cx,
        ))
        .child(dropdown_row(
            state,
            "settings-history",
            t("settings.historyStates"),
            performance.history_states.to_string(),
            history_options(),
            history_index(performance.history_states),
            cx,
        ))
        .child(dropdown_row(
            state,
            "settings-autosave",
            t("settings.autosave"),
            autosave_value(performance),
            autosave_options(),
            autosave_index(performance.autosave_interval_secs),
            cx,
        ))
        .child(clear_cache_row(cx))
        .child(readout(performance))
}

fn clear_cache_row(cx: &gpui_kit::Context<crate::app::App>) -> Div {
    let label = t("settings.clearCache");
    h_flex().w_full().justify_end().pt(px(4.0)).child(
        Button::new("settings-clear-cache")
            .h(px(FIELD_H))
            .w(px(CONTROL_W))
            .rounded(px(4.0))
            .border_1()
            .border_color(color::FIELD_BORDER)
            .bg(color::FIELD)
            .text_size(px(11.5))
            .text_color(color::TEXT)
            .accessibility_label(label.clone())
            .label(label)
            .on_click(cx.listener(|app, _: &gpui_kit::ClickEvent, _window, cx| {
                cx.stop_propagation();
                app.clear_caches(cx);
            })),
    )
}

fn autosave_options() -> Vec<String> {
    vec![
        t("settings.autosaveOff"),
        t("settings.autosave1Min"),
        t("settings.autosave3Min"),
        t("settings.autosave5Min"),
    ]
}

fn autosave_index(secs: u64) -> usize {
    [0, 60, 180, 300]
        .into_iter()
        .position(|candidate| candidate == secs)
        .unwrap_or(1)
}

fn autosave_value(performance: PerformanceSnapshot) -> String {
    autosave_options()
        .get(autosave_index(performance.autosave_interval_secs))
        .cloned()
        .unwrap_or_default()
}

fn section_label(text: String) -> Div {
    div()
        .text_size(px(11.0))
        .font_weight(FontWeight(700.))
        .text_color(color::TEXT_DIM)
        .child(text)
}

fn language_row(state: &Entity<AppState>, cx: &gpui_kit::Context<crate::app::App>) -> Div {
    let locales = i18n::locales();
    let current = i18n::locale();
    let active = locales
        .iter()
        .position(|candidate| *candidate == current)
        .unwrap_or_default();
    let options: Vec<String> = locales.iter().map(|locale| locale.name()).collect();
    dropdown_row(
        state,
        "settings-language",
        t("settings.language"),
        current.name(),
        options,
        active,
        cx,
    )
}

/// One labelled dropdown. The floating list is deferred so it paints above the
/// dialog chrome and receives its own clicks.
fn dropdown_row(
    state: &Entity<AppState>,
    id: &'static str,
    label: String,
    value: String,
    options: Vec<String>,
    active: usize,
    cx: &gpui_kit::Context<crate::app::App>,
) -> Div {
    let count = options.len();
    let open = state.read(cx).open_select == Some(id);
    let trigger = h_flex()
        .id(id)
        .test_support()
        .h(px(FIELD_H))
        .w(px(CONTROL_W))
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .px(px(8.0))
        .rounded(px(4.0))
        .border_1()
        .border_color(color::FIELD_BORDER)
        .bg(color::FIELD)
        .text_size(px(11.5))
        .text_color(color::TEXT)
        .hover(|style| {
            style
                .border_color(color::TEXT_DIM)
                .bg(ui::BUTTON_SECONDARY_HOVER)
        })
        .active(|style| style.bg(ui::BUTTON_SECONDARY_ACTIVE))
        .on_click(
            cx.listener(move |app, _: &gpui_kit::ClickEvent, _window, cx| {
                cx.stop_propagation();
                app.toggle_select_stay(id, active, count, cx);
            }),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .font_weight(FontWeight(500.))
                .child(value),
        )
        .child(
            Icon::default()
                .data(icons::CHEVRON_DOWN)
                .size(px(10.0))
                .text_color(color::TEXT_DIM),
        );
    let mut wrapper = div().relative().flex_none().child(trigger);
    if open {
        wrapper = wrapper.child(gpui_kit::deferred(
            crate::views::option_bar::controls::floating_options_panel(
                id,
                &options,
                active,
                FIELD_H + TRIGGER_GAP,
                0.0,
                CONTROL_W,
                cx,
            ),
        ));
    }
    h_flex()
        .w_full()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .text_size(px(11.5))
                .text_color(color::TEXT_DIM)
                .child(label),
        )
        .child(wrapper)
}

fn readout(performance: PerformanceSnapshot) -> Div {
    div()
        .w_full()
        .text_right()
        .text_size(px(11.0))
        .text_color(color::TEXT_DIM)
        .child(format!(
            "{}: {} / {}",
            t("settings.memoryUsage"),
            memory::format_bytes(performance.memory_used_bytes),
            memory::format_bytes(performance.memory_limit_bytes),
        ))
}

fn viewport_value(performance: PerformanceSnapshot) -> String {
    if performance.gpu_auto {
        t("settings.viewportAuto")
    } else {
        t("settings.viewportCpu")
    }
}

fn memory_options() -> Vec<String> {
    vec![
        t("settings.memoryAuto"),
        "1 GiB".to_owned(),
        "2 GiB".to_owned(),
        "4 GiB".to_owned(),
        "8 GiB".to_owned(),
    ]
}

fn memory_value(performance: PerformanceSnapshot) -> String {
    match performance.memory_limit_mb {
        None => t("settings.memoryAuto"),
        Some(mib) => match memory_index(Some(mib)) {
            0 => memory::format_bytes(u64::from(mib) * memory::MIB),
            index => memory_options()[index].clone(),
        },
    }
}

fn memory_index(limit_mb: Option<u32>) -> usize {
    match limit_mb {
        Some(1024) => 1,
        Some(2048) => 2,
        Some(4096) => 3,
        Some(8192) => 4,
        _ => 0,
    }
}

fn history_options() -> Vec<String> {
    ["25", "50", "100", "200"]
        .into_iter()
        .map(str::to_owned)
        .collect()
}

fn history_index(states: usize) -> usize {
    [25, 50, 100, 200]
        .into_iter()
        .position(|candidate| candidate == states)
        .unwrap_or(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_manual_memory_limit_is_labelled_with_its_size_not_auto() {
        let performance = PerformanceSnapshot {
            memory_used_bytes: 0,
            memory_limit_bytes: 3 * memory::GIB,
            gpu_auto: true,
            memory_limit_mb: Some(3072),
            history_states: 50,
            autosave_interval_secs: 60,
        };
        assert_eq!(memory_value(performance), "3.0 GiB");
    }
}
