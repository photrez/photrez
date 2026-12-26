//! The Export dialog: format, quality and the path prompt.
use rust_i18n::t;

use super::*;

/// Export dialog: format, quality and the path prompt.
pub(super) fn export_body(
    state: &Entity<AppState>,
    document_size: Option<(u32, u32)>,
    cx: &gpui_kit::Context<crate::app::App>,
) -> Div {
    use crate::state::{ExportFormat, SliderTarget};
    use crate::views::option_bar::slider_surface::BarSliderSurface;

    let (format, quality, open, name, done_name, export_error) = {
        let s = state.read(cx);
        (
            s.export_format,
            s.export_quality,
            s.export_format_open,
            s.document_name.clone(),
            s.export_done_name.clone(),
            s.export_error.clone(),
        )
    };
    let size = document_size;

    let card =
        h_flex()
            .gap(px(12.0))
            .items_center()
            .p(px(10.0))
            .rounded(px(6.0))
            .border_1()
            .border_color(color::BORDER)
            .bg(color::FIELD)
            .child(
                div()
                    .w(px(36.0))
                    .h(px(36.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(4.0))
                    .border_1()
                    .border_color(color::BORDER)
                    .child(
                        Icon::default()
                            .data(icons::IMAGE)
                            .size(px(20.0))
                            .text_color(color::ACCENT),
                    ),
            )
            .child(
                v_flex()
                    .gap(px(2.0))
                    .min_w(px(0.0))
                    .child(
                        div()
                            .text_size(px(12.0))
                            .font_weight(FontWeight(600.0))
                            .text_color(color::TEXT)
                            .child(name),
                    )
                    .child(div().text_size(px(11.0)).text_color(color::TEXT_DIM).child(
                        match size {
                            Some((w, h)) => format!("{} \u{00d7} {} px \u{00b7} RGB 8-bit", w, h),
                            None => String::from(t!("dialogs.export.noDocument")),
                        },
                    )),
            );

    let toggle_state = state.clone();
    let trigger = div()
        .id("export-format-trigger")
        .test_support()
        .h(px(30.0))
        .w_full()
        .flex()
        .items_center()
        .justify_between()
        .px(px(10.0))
        .rounded(px(4.0))
        .border_1()
        .border_color(color::FIELD_BORDER)
        .bg(color::FIELD)
        .hover(|s| {
            s.border_color(color::TEXT_DIM)
                .bg(ui::BUTTON_SECONDARY_HOVER)
        })
        .active(|s| s.bg(ui::BUTTON_SECONDARY_ACTIVE))
        .on_click(
            cx.listener(move |_app, _: &gpui_kit::ClickEvent, _window, cx| {
                cx.stop_propagation();
                toggle_state.update(cx, |state, _| {
                    state.export_format_open = !state.export_format_open;
                });
                cx.notify();
            }),
        )
        .child(
            div()
                .text_size(px(12.0))
                .font_weight(FontWeight(500.0))
                .text_color(color::TEXT)
                .child(format.label()),
        )
        .child(
            Icon::default()
                .data(icons::CHEVRON_DOWN)
                .size(px(12.0))
                .text_color(color::TEXT_DIM),
        );

    let mut format_section = v_flex().w_full().gap(px(6.0)).child(
        div()
            .text_size(px(11.0))
            .font_weight(FontWeight(700.0))
            .text_color(color::TEXT_DIM)
            .child(String::from(t!("dialogs.export.format")).to_uppercase()),
    );
    let mut trigger_wrapper = div().relative().w_full().child(trigger);
    if open {
        // Deferred paints the format list above dialog chrome without expanding the form.
        let formats = [ExportFormat::Png, ExportFormat::Jpeg, ExportFormat::WebP];
        let options: Vec<String> = formats
            .iter()
            .map(|candidate| candidate.label().to_string())
            .collect();
        let active = formats
            .iter()
            .position(|candidate| *candidate == format)
            .unwrap_or(0);
        trigger_wrapper = trigger_wrapper.child(gpui_kit::deferred(
            crate::views::option_bar::controls::floating_options_panel(
                "export-format",
                &options,
                active,
                34.0,
                0.0,
                320.0,
                cx,
            ),
        ));
    }
    format_section = format_section.child(trigger_wrapper);
    let description = match format {
        ExportFormat::Png => String::from(t!("dialogs.export.formats.pngDesc")),
        ExportFormat::Jpeg => String::from(t!("dialogs.export.formats.jpegDesc")),
        ExportFormat::WebP => String::from(t!("dialogs.export.formats.webpDesc")),
    };
    format_section = format_section.child(
        div()
            .text_size(px(11.0))
            .text_color(color::TEXT_DIM)
            .child(description),
    );

    let mut body = v_flex().gap(px(16.0)).w_full();
    if let Some(done_name) = done_name {
        body = body.child(
            div()
                .id("export-done-banner")
                .test_support()
                .w_full()
                .px(px(10.0))
                .py(px(8.0))
                .rounded(px(6.0))
                .border_1()
                .border_color(color::GREEN_400)
                .bg(gpui_kit::rgba(0x4ade801a))
                .text_size(px(11.0))
                .text_color(color::GREEN_400)
                .child(crate::i18n::t_args(
                    "dialogs.export.saved",
                    &[("name", done_name.as_str())],
                )),
        );
    }
    if let Some(err) = export_error {
        body = body.child(
            div()
                .id("export-error-banner")
                .test_support()
                .w_full()
                .px(px(10.0))
                .py(px(8.0))
                .rounded(px(6.0))
                .border_1()
                .border_color(color::RED_400)
                .bg(gpui_kit::rgba(0xf871711a))
                .text_size(px(11.0))
                .text_color(color::RED_400)
                .child(err),
        );
    }
    body = body.child(card);
    body = body.child(format_section);

    if format == ExportFormat::Jpeg {
        let percent = f32::from(quality.clamp(1, 100)) / 100.0;
        let track =
            div()
                .w_full()
                .h(px(24.0))
                .flex()
                .items_center()
                .child(crate::components::ui::slider(
                    percent * 100.0,
                    None,
                    crate::components::ui::SliderKind::Default,
                    true,
                ));
        let (bounds, capture, focus) = {
            let s = state.read(cx);
            (
                s.bounds.export_quality_slider.clone(),
                s.bounds.slider_capture.clone(),
                s.slider_focus_for(SliderTarget::ExportQuality),
            )
        };
        let quality_text = match quality {
            90..=100 => String::from(t!("dialogs.export.qualities.veryHigh")),
            70..=89 => String::from(t!("dialogs.export.qualities.high")),
            _ => String::from(t!("dialogs.export.qualities.medium")),
        };
        // Arrows step quality across the same 1..=100 range the pointer maps.
        let mut quality_track = div()
            .id("export-quality")
            .test_support()
            .w_full()
            .h(px(24.0))
            .aria_label(String::from(t!("dialogs.export.quality")));
        quality_track = crate::views::option_bar::slider_surface::track_focus_and_keys(
            quality_track,
            &focus,
            SliderTarget::ExportQuality,
            cx,
        );
        quality_track = quality_track.child(BarSliderSurface::new(
            track,
            cx.entity().downgrade(),
            SliderTarget::ExportQuality,
            bounds,
            capture,
            focus,
        ));
        body = body.child(
            v_flex()
                .w_full()
                .gap(px(6.0))
                .pt(px(16.0))
                .border_t_1()
                .border_color(color::BORDER)
                .child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_size(px(11.0))
                                .font_weight(FontWeight(700.0))
                                .text_color(color::TEXT_DIM)
                                .child(String::from(t!("dialogs.export.quality")).to_uppercase()),
                        )
                        .child(
                            div()
                                .text_size(px(11.0))
                                .font_weight(FontWeight(700.0))
                                .text_color(color::TEXT)
                                .child(format!("{quality}%")),
                        ),
                )
                .child(quality_track)
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(color::TEXT_DIM)
                        .child(quality_text),
                ),
        );
    }

    body
}

pub(super) fn save_flatten_body(
    state: &Entity<AppState>,
    cx: &gpui_kit::Context<crate::app::App>,
) -> Div {
    let (layer_count, save_backup) = state
        .read(cx)
        .save_flatten
        .as_ref()
        .map(|flatten| (flatten.layer_count, flatten.save_ptz_backup))
        .unwrap_or((1, true));
    let message = format!(
        "This will flatten {layer_count} layers into a single image. Individual layers cannot be recovered after closing this document."
    );
    v_flex()
        .gap(px(12.0))
        .w_full()
        .child(
            div()
                .font_family(ui::FONT_UI)
                .text_size(px(12.0))
                .line_height(px(18.0))
                .text_color(color::TEXT)
                .child(message),
        )
        .child(
            h_flex()
                .id("save-flatten-backup")
                .test_support()
                .items_center()
                .gap(px(8.0))
                .min_h(px(24.0))
                .cursor_pointer()
                .on_click(cx.listener(|app, _: &gpui_kit::ClickEvent, _window, cx| {
                    cx.stop_propagation();
                    app.toggle_save_flatten_backup(cx);
                }))
                .child(ui::desktop_checkbox_box(save_backup))
                .child(
                    div()
                        .font_family(ui::FONT_UI)
                        .text_size(px(12.0))
                        .text_color(color::TEXT)
                        .child("Also save a project backup (.ptz) to preserve layers"),
                ),
        )
}

pub(super) fn save_quality_body(
    state: &Entity<AppState>,
    cx: &gpui_kit::Context<crate::app::App>,
) -> Div {
    let quality = state
        .read(cx)
        .save_quality
        .as_ref()
        .map(|q| q.quality)
        .unwrap_or(92);
    let quality_text = match quality {
        90..=100 => String::from(t!("dialogs.export.qualities.veryHigh")),
        70..=89 => String::from(t!("dialogs.export.qualities.high")),
        _ => String::from(t!("dialogs.export.qualities.medium")),
    };
    let presets = [70u8, 80, 90, 92, 100];
    let mut preset_row = h_flex().gap(px(6.0)).items_center();
    for preset in presets {
        let active = quality == preset;
        preset_row = preset_row.child(
            div()
                .id(("save-quality-preset", usize::from(preset)))
                .test_support()
                .h(px(26.0))
                .px(px(8.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(4.0))
                .border_1()
                .border_color(if active {
                    color::ACCENT
                } else {
                    color::FIELD_BORDER
                })
                .bg(if active { color::ACCENT } else { color::FIELD })
                .text_size(px(11.0))
                .font_weight(FontWeight(600.0))
                .text_color(if active { color::WHITE } else { color::TEXT })
                .cursor_pointer()
                .on_click(
                    cx.listener(move |app, _: &gpui_kit::ClickEvent, _window, cx| {
                        cx.stop_propagation();
                        app.set_save_quality(preset, cx);
                    }),
                )
                .child(format!("{preset}%")),
        );
    }
    let step_down = div()
        .id("save-quality-down")
        .test_support()
        .h(px(26.0))
        .px(px(10.0))
        .flex()
        .items_center()
        .rounded(px(4.0))
        .border_1()
        .border_color(color::FIELD_BORDER)
        .bg(color::FIELD)
        .text_size(px(12.0))
        .text_color(color::TEXT)
        .cursor_pointer()
        .on_click(
            cx.listener(move |app, _: &gpui_kit::ClickEvent, _window, cx| {
                cx.stop_propagation();
                app.set_save_quality(quality.saturating_sub(5).max(1), cx);
            }),
        )
        .child("-5");
    let step_up = div()
        .id("save-quality-up")
        .test_support()
        .h(px(26.0))
        .px(px(10.0))
        .flex()
        .items_center()
        .rounded(px(4.0))
        .border_1()
        .border_color(color::FIELD_BORDER)
        .bg(color::FIELD)
        .text_size(px(12.0))
        .text_color(color::TEXT)
        .cursor_pointer()
        .on_click(
            cx.listener(move |app, _: &gpui_kit::ClickEvent, _window, cx| {
                cx.stop_propagation();
                app.set_save_quality(quality.saturating_add(5).min(100), cx);
            }),
        )
        .child("+5");
    v_flex()
        .gap(px(12.0))
        .w_full()
        .child(
            h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_size(px(11.0))
                        .font_weight(FontWeight(700.0))
                        .text_color(color::TEXT_DIM)
                        .child(String::from(t!("dialogs.export.quality")).to_uppercase()),
                )
                .child(
                    div()
                        .id("save-quality-value")
                        .test_support()
                        .text_size(px(12.0))
                        .font_weight(FontWeight(700.0))
                        .text_color(color::TEXT)
                        .child(format!("{quality}%")),
                ),
        )
        .child(
            h_flex()
                .gap(px(8.0))
                .items_center()
                .child(step_down)
                .child(preset_row)
                .child(step_up),
        )
        .child(
            div()
                .text_size(px(11.0))
                .text_color(color::TEXT_DIM)
                .child(quality_text),
        )
}
