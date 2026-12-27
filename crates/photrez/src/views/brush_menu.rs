//! The live brush/eraser right-click menu.
//!
//! A 244px panel at the pointer, clamped into the window: a live tip preview
//! beside the size and hardness rows, the strength row, the 2-column preset
//! grid and a centred Reset. The panel reads and writes `AppState`'s paint
//! settings through the shared slider surface, so a drag keeps tracking
//! outside the track.

use std::sync::{Arc, Mutex, OnceLock};

use gpui_kit::base::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    Div, Entity, FontWeight, ImageSource, RenderImage, TestSupportExt, div, img, px, relative,
};
use photrez_core::raster::brush::tip::brush_alpha;

use crate::app::tool_settings::BRUSH_PRESETS;
use crate::components::ui::{self, SliderKind};
use crate::display::canvas_bridge::render_image_from_rgba;
use crate::i18n::t;
use crate::state::{AppState, SliderTarget, ToolId};
use crate::tokens::color;
use crate::views::option_bar::slider_surface::BarSliderSurface;

const MENU_W: f32 = 244.0;
const PAD: f32 = 12.0;
const GAP: f32 = 10.0;
const BLOCK_GAP: f32 = 4.0;
const SLIDER_H: f32 = 18.0;
const LABEL_H: f32 = 17.0;
const LABEL_TEXT: f32 = 11.0;
const PREVIEW: f32 = 56.0;
const PREVIEW_IMAGE_SIZE: u32 = 64;
const PRESET_H: f32 = 30.0;
const SWATCH: f32 = 20.0;
const SWATCH_IMAGE_SIZE: u32 = 32;
const RESET_H: f32 = 28.0;
const R3: f32 = 3.0;
const R4: f32 = 4.0;

struct PreviewCacheEntry {
    hardness_percent: u8,
    strength_percent: u8,
    image: Arc<RenderImage>,
}

static PRESET_SWATCH_CACHE: OnceLock<Vec<Option<Arc<RenderImage>>>> = OnceLock::new();
static PREVIEW_IMAGE_CACHE: Mutex<Option<PreviewCacheEntry>> = Mutex::new(None);

const PRESET_NAMES: [&str; 6] = [
    "Hard Round",
    "Soft Round",
    "Detail",
    "Large Soft",
    "Hard Eraser",
    "Soft Eraser",
]; // i18n-exempt: brush preset names (no catalog key)

/// One slider block's height: header line plus the track.
fn slider_block_h() -> f32 {
    LABEL_H + BLOCK_GAP + SLIDER_H
}

fn render_tip_rgba(hardness: f64, strength: f64, size: u32) -> Vec<u8> {
    let mut rgba = vec![0u8; size as usize * size as usize * 4];
    let center = (size as f64 - 1.0) / 2.0;
    let radius = (size as f64 / 2.0 - 1.0).max(1.0);
    let strength = strength.clamp(0.0, 1.0);
    for y in 0..size {
        let dy = y as f64 - center;
        for x in 0..size {
            let dx = x as f64 - center;
            let distance = (dx * dx + dy * dy).sqrt();
            let edge_aa = (radius + 0.5 - distance).clamp(0.0, 1.0);
            if edge_aa <= 0.0 {
                continue;
            }
            let r_norm = (distance / radius).min(1.0);
            let alpha = (brush_alpha(r_norm, hardness) * edge_aa * strength * 255.0).round() as u8;
            let offset = (y as usize * size as usize + x as usize) * 4;
            rgba[offset] = 255;
            rgba[offset + 1] = 255;
            rgba[offset + 2] = 255;
            rgba[offset + 3] = alpha;
        }
    }
    rgba
}

fn render_tip_image(hardness: f64, strength: f64, size: u32) -> Option<Arc<RenderImage>> {
    let rgba = render_tip_rgba(hardness, strength, size);
    render_image_from_rgba(size, size, &rgba)
}

fn cached_preview_image(hardness: f64, strength: f64) -> Option<Arc<RenderImage>> {
    let hardness_percent = (hardness.clamp(0.0, 1.0) * 100.0).round() as u8;
    let strength_percent = (strength.clamp(0.0, 1.0) * 100.0).round() as u8;
    if let Ok(mut guard) = PREVIEW_IMAGE_CACHE.lock() {
        if let Some(entry) = guard.as_ref()
            && entry.hardness_percent == hardness_percent
            && entry.strength_percent == strength_percent
        {
            return Some(Arc::clone(&entry.image));
        }
        let image = render_tip_image(
            f64::from(hardness_percent) / 100.0,
            f64::from(strength_percent) / 100.0,
            PREVIEW_IMAGE_SIZE,
        )?;
        *guard = Some(PreviewCacheEntry {
            hardness_percent,
            strength_percent,
            image: Arc::clone(&image),
        });
        return Some(image);
    }
    render_tip_image(hardness, strength, PREVIEW_IMAGE_SIZE)
}

fn cached_preset_swatch(index: usize) -> Option<Arc<RenderImage>> {
    let cache = PRESET_SWATCH_CACHE.get_or_init(|| {
        BRUSH_PRESETS
            .iter()
            .map(|spec| render_tip_image(spec.1, 1.0, SWATCH_IMAGE_SIZE))
            .collect()
    });
    cache.get(index).and_then(Clone::clone)
}

pub(crate) fn render(
    state: &Entity<AppState>,
    window: &gpui_kit::Window,
    cx: &gpui_kit::Context<crate::app::App>,
) -> impl IntoElement {
    let Some((x, y)) = state.read(cx).brush_menu else {
        return div();
    };

    let (eraser, size, hardness, opacity, preset) = {
        let s = state.read(cx);
        let eraser = s.active_tool == ToolId::Eraser;
        if eraser {
            (
                true,
                s.eraser.size,
                s.eraser.hardness,
                s.eraser.opacity,
                s.eraser_preset_index,
            )
        } else {
            (
                false,
                s.brush.size,
                s.brush.hardness,
                s.brush.opacity,
                s.brush_preset_index,
            )
        }
    };
    let visible: Vec<usize> = BRUSH_PRESETS
        .iter()
        .enumerate()
        .filter(|(_, spec)| eraser || !spec.5)
        .map(|(index, _)| index)
        .collect();
    let preset_rows = visible.len().div_ceil(2);

    // The panel's own height, from the same blocks the layout below emits.
    let header_h = PREVIEW.max(2.0 * slider_block_h() + BLOCK_GAP);
    let content_h = PAD * 2.0
        + header_h
        + GAP
        + slider_block_h()
        + GAP
        + preset_rows as f32 * PRESET_H
        + preset_rows.saturating_sub(1) as f32 * BLOCK_GAP
        + GAP
        + 1.0
        + GAP
        + RESET_H;
    let viewport = window.viewport_size();
    let left = x.min((f32::from(viewport.width) - (MENU_W + 20.0)).max(0.0));
    let top = y.min((f32::from(viewport.height) - content_h - 8.0).max(0.0));

    let stop = cx.listener(|_app, _: &gpui_kit::ClickEvent, _window, cx| {
        cx.stop_propagation();
    });

    let size_percent = crate::app::brush_menu::paint_size_to_slider(size) as f32;
    let hardness_percent = (hardness * 100.0).round() as f32;
    let strength_percent = (opacity * 100.0).round() as f32;
    let (size_bounds, hardness_bounds, strength_bounds, capture) = {
        let s = state.read(cx);
        (
            s.bounds.brush_menu_size.clone(),
            s.bounds.brush_menu_hardness.clone(),
            s.bounds.brush_menu_strength.clone(),
            s.bounds.brush_menu_capture.clone(),
        )
    };

    let slider_row =
        |id: &'static str,
         field_id: &'static str,
         label: String,
         display: String,
         visual: Div,
         target: SliderTarget,
         bounds: std::rc::Rc<std::cell::Cell<Option<gpui_kit::Bounds<gpui_kit::Pixels>>>>|
         -> Div {
            // A click focuses the track and arrows step the same 0..=100
            // position a drag sets.
            let focus = state.read(cx).slider_focus_for(target);
            let session = state.read(cx).num_field.clone();
            let editing = session
                .as_ref()
                .filter(|field| field.id == field_id)
                .map(|field| field.edit.clone());
            let badge_child = match editing {
                Some(buffer) => crate::text_edit::inline_text_view(
                    crate::text_edit::ActiveTextTarget::NumField(field_id),
                    &buffer,
                    crate::text_edit::InlineTextStyle {
                        font_family: ui::FONT_MONO,
                        font_size: LABEL_TEXT,
                        font_weight: FontWeight(400.),
                        text_color: color::TEXT,
                        centered: false,
                    },
                    cx,
                )
                .into_any_element(),
                None => div()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .child(display)
                    .into_any_element(),
            };
            let badge_focus = state.read(cx).num_field_focus_for(field_id);
            let mut badge = div()
                .id(format!("{id}-value"))
                .test_support()
                .h(px(LABEL_H))
                .min_w(px(40.0))
                .px(px(4.0))
                .overflow_hidden()
                .flex()
                .items_center()
                .justify_end()
                .rounded(px(R3))
                .font_family(ui::FONT_MONO)
                .text_size(px(LABEL_TEXT))
                .text_color(color::TEXT)
                .cursor(gpui_kit::CursorStyle::IBeam)
                .hover(|style| style.bg(ui::HOVER_FILL))
                .on_click(
                    cx.listener(move |app, event: &gpui_kit::ClickEvent, window, cx| {
                        cx.stop_propagation();
                        if event.is_keyboard() {
                            return;
                        }
                        app.begin_brush_field(field_id, window, cx);
                    }),
                )
                .child(badge_child);
            if let Some(handle) = badge_focus {
                badge = ui::tabbable_focus(badge, &handle)
                    .key_context("NumField")
                    .on_key_down(cx.listener(
                        move |app, event: &gpui_kit::KeyDownEvent, window, cx| {
                            app.num_field_key_in_row(
                                field_id,
                                event,
                                window,
                                |app, window, cx| app.begin_brush_field(field_id, window, cx),
                                cx,
                            );
                        },
                    ));
            }
            let track = h_flex()
                .id(id)
                .test_support()
                .w_full()
                .h(px(SLIDER_H))
                .items_center()
                .aria_label(label.clone());
            let track =
                super::option_bar::slider_surface::track_focus_and_keys(track, &focus, target, cx);
            let track = track.child(BarSliderSurface::new(
                visual,
                cx.entity().downgrade(),
                target,
                bounds,
                capture.clone(),
                focus,
            ));
            v_flex()
                .w_full()
                .gap(px(BLOCK_GAP))
                .child(
                    h_flex()
                        .w_full()
                        .h(px(LABEL_H))
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_size(px(LABEL_TEXT))
                                .font_family(ui::FONT_UI)
                                .font_weight(FontWeight(500.0))
                                .text_color(color::TEXT_DIM)
                                .child(label),
                        )
                        .child(badge),
                )
                .child(track)
        };

    let preview_well = v_flex()
        .id("brush-menu-preview")
        .test_support()
        .size(px(PREVIEW))
        .flex_none()
        .items_center()
        .justify_center()
        .p(px(4.0))
        .rounded(px(R4))
        .border_1()
        .border_color(color::BORDER)
        .bg(color::CANVAS)
        .when_some(cached_preview_image(hardness, opacity), |el, image| {
            el.child(img(ImageSource::Render(image)).size_full())
        });

    let mut presets = v_flex().w_full().gap(px(BLOCK_GAP));
    for chunk in visible.chunks(2) {
        let mut row = h_flex().w_full().gap(px(BLOCK_GAP));
        for &index in chunk {
            let selected = preset == index;
            let swatch = v_flex()
                .size(px(SWATCH))
                .flex_none()
                .items_center()
                .justify_center()
                .p(px(2.0))
                .rounded(px(R3))
                .bg(color::CANVAS)
                .when_some(cached_preset_swatch(index), |el, image| {
                    el.child(img(ImageSource::Render(image)).size_full())
                });
            row = row.child(
                h_flex()
                    .id(format!("brush-menu-preset-{index}"))
                    .test_support()
                    .flex_1()
                    .h(px(PRESET_H))
                    .items_center()
                    .gap(px(6.0))
                    .rounded(px(R4))
                    .border_1()
                    .border_color(if selected {
                        gpui_kit::Hsla {
                            h: color::ACCENT.h,
                            s: color::ACCENT.s,
                            l: color::ACCENT.l,
                            a: 0.4,
                        }
                    } else {
                        color::FIELD_BORDER
                    })
                    .bg(color::FIELD)
                    .px(px(6.0))
                    .text_size(px(LABEL_TEXT))
                    .font_family(ui::FONT_UI)
                    .line_height(relative(1.5))
                    .text_color(if selected { color::ACCENT } else { color::TEXT })
                    .hover(|style| style.bg(ui::HOVER_FILL))
                    .active(|style| style.bg(ui::PRESS_FILL))
                    .on_click(
                        cx.listener(move |app, _: &gpui_kit::ClickEvent, _window, cx| {
                            cx.stop_propagation();
                            app.brush_menu_apply_preset(index, cx);
                        }),
                    )
                    .child(swatch)
                    .child(
                        PRESET_NAMES
                            .get(index)
                            .copied()
                            .unwrap_or("Preset")
                            .to_string(),
                    ),
            );
        }
        presets = presets.child(row);
    }

    let reset = div()
        .id("brush-menu-reset")
        .test_support()
        .w_full()
        .h(px(RESET_H))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(R4))
        .border_1()
        .border_color(color::FIELD_BORDER)
        .bg(color::FIELD)
        .text_size(px(LABEL_TEXT))
        .font_family(ui::FONT_UI)
        .text_center()
        .text_color(color::TEXT)
        .hover(|style| style.bg(ui::HOVER_FILL))
        .active(|style| style.bg(ui::PRESS_FILL))
        .on_click(cx.listener(|app, _: &gpui_kit::ClickEvent, _window, cx| {
            cx.stop_propagation();
            app.brush_menu_reset(cx);
        }))
        .child(t("common.reset").to_string());

    let panel = v_flex()
        .id("brush-menu")
        .test_support()
        .absolute()
        .left(px(left))
        .top(px(top))
        .w(px(MENU_W))
        .flex()
        .flex_col()
        .gap(px(GAP))
        .rounded(px(6.0))
        .border_1()
        .border_color(color::FIELD_BORDER)
        .bg(color::PANEL)
        .p(px(PAD))
        .occlude()
        .shadow(ui::shadow_popover())
        .on_click(stop)
        .child(
            h_flex()
                .w_full()
                .gap(px(GAP))
                .items_center()
                .child(preview_well)
                .child(
                    v_flex()
                        .flex_1()
                        .min_w(px(0.0))
                        .gap(px(BLOCK_GAP))
                        .child(slider_row(
                            "brush-menu-size",
                            "opt-brush-size",
                            t("tools.options.size").to_string(),
                            format!("{size:.0} px"),
                            ui::slider(size_percent, None, SliderKind::Default, true),
                            SliderTarget::BrushMenuSize,
                            size_bounds,
                        ))
                        .child(slider_row(
                            "brush-menu-hardness",
                            "opt-brush-hardness",
                            t("tools.options.hardness").to_string(),
                            format!("{}%", hardness_percent as i32),
                            ui::slider(hardness_percent, None, SliderKind::BrushHardness, true),
                            SliderTarget::BrushMenuHardness,
                            hardness_bounds,
                        )),
                ),
        )
        .child(slider_row(
            "brush-menu-strength",
            "opt-brush-opacity",
            t("tools.options.strength").to_string(),
            format!("{}%", strength_percent as i32),
            ui::slider(strength_percent, None, SliderKind::Alpha, true),
            SliderTarget::BrushMenuStrength,
            strength_bounds,
        ))
        .child(presets)
        .child(
            v_flex()
                .w_full()
                .gap(px(GAP))
                .child(div().w_full().h(px(1.0)).bg(color::DIVIDER))
                .child(reset),
        );

    v_flex()
        .absolute()
        .inset(px(0.0))
        .child(crate::views::option_bar::SelectPanelSurface::new(
            panel,
            state.read(cx).bounds.brush_menu_panel.clone(),
        ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn render_tip_rgba_produces_antialiased_circular_alpha() {
        let rgba = render_tip_rgba(1.0, 1.0, PREVIEW_IMAGE_SIZE);
        assert_eq!(
            rgba.len(),
            PREVIEW_IMAGE_SIZE as usize * PREVIEW_IMAGE_SIZE as usize * 4
        );
        let center_offset = ((PREVIEW_IMAGE_SIZE / 2) as usize * PREVIEW_IMAGE_SIZE as usize
            + (PREVIEW_IMAGE_SIZE / 2) as usize)
            * 4;
        assert_eq!(rgba[center_offset + 3], 255);
        assert_eq!(rgba[3], 0);
    }

    #[test]
    fn tip_image_caches_reuse_render_images() {
        let first = cached_preview_image(0.8, 0.75).expect("preview image");
        let second = cached_preview_image(0.8, 0.75).expect("cached preview image");
        assert!(Arc::ptr_eq(&first, &second));

        let preset_a = cached_preset_swatch(0).expect("preset swatch");
        let preset_b = cached_preset_swatch(0).expect("cached preset swatch");
        assert!(Arc::ptr_eq(&preset_a, &preset_b));
    }
}
