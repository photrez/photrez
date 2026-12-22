//! The Crop bar: its parameters and items, and the ratio, unit and size machinery
//! the ratio control opens.
use rust_i18n::t;

use super::*;
use gpui_kit::component::Sizable;
use gpui_kit::component::button::{Button, ButtonCustomVariant, ButtonVariants};

/// Resting crop bar: `cropMode="free"` → ratio reads "Free"; both `Delete` and
/// `Fill BG` ship checked; the fill colour block is visible (`fill_enabled`).
pub fn crop_params() -> CropParams {
    CropParams {
        pill_label: PILL_LABEL_CROP_KEY,
        ratio_prefix: "tools.options.aspectRatio",
        ratio_value: "crop.free",
        delete_id: "opt-crop-delete",
        delete_label: "Delete", // i18n-exempt: not in catalog
        delete_checked: true,
        fill_id: "opt-crop-fill",
        fill_label: "Fill BG", // i18n-exempt: not in catalog
        fill_checked: true,
        use_bg_label: "Use BG", // i18n-exempt: not in catalog
        cancel_label: "common.cancel",
        apply_label: "common.apply",
    }
}

/// The `Crop` variant — at the resting 781px capture.
///
/// The ratio mode rests on `"free"`, the ratio dropdown is closed, and
/// `fill_enabled` is true. Straighten, rotation, guide, and Classic controls move
/// into More when the bar overflows.
/// Element order reads, line-for-line:
///
/// `pill` ⟵ `Divider` ⟵ `Aspect Ratio: Free` ⟵ `Divider` ⟵ `Delete` ⟵
/// `Fill BG` ⟵ `white swatch + Use BG` ⟵ `Divider` ⟵ straighten, rotation,
/// guides, and Classic controls (inline or in More) ⟵ `Divider` ⟵ `Cancel` ⟵ `Apply`.
pub(super) fn crop_items(
    state: &gpui_kit::Entity<AppState>,
    row: Div,
    cx: &Context<crate::app::App>,
    more: &mut Option<Div>,
) -> Div {
    let (
        delete_checked,
        fill_checked,
        bg_color,
        guides,
        interaction,
        more_open,
        mode,
        aspect,
        recents,
        ratio_open,
        size_w,
        size_h,
        unit,
        unit_open,
        edit,
        edit_custom,
        field,
    ) = {
        let s = state.read(cx);
        (
            s.crop.delete_pixels,
            s.crop.fill_background,
            s.bg_color,
            s.crop.guides,
            s.crop.interaction,
            s.more_open,
            s.crop.mode,
            s.crop.aspect,
            s.crop.recent_ratios.clone(),
            s.crop.ratio_open,
            s.crop.size_w.clone(),
            s.crop.size_h.clone(),
            s.crop.size_unit,
            s.crop.unit_open,
            s.crop.edit.clone(),
            s.crop.edit_field == crate::crop_geometry::CropField::Custom,
            s.crop.size_field,
        )
    };
    let custom_active = mode == crate::crop_aspect::CropMode::Ratio
        && aspect.is_some_and(|a| {
            !crate::crop_aspect::CROP_PRESETS
                .iter()
                .any(|(p, _)| *p == a)
        });
    let (ratio_bounds, unit_bounds) = {
        let s = state.read(cx);
        (s.bounds.crop_ratio.clone(), s.bounds.crop_unit.clone())
    };
    let p = crop_params();
    let row = row
        .child(tool_pill(
            icons::with_stroke(icons::CROP, STROKE_PILL),
            String::from(t!(p.pill_label)),
        ))
        .child(divider())
        .child(crop_ratio_control(
            &String::from(t!(p.ratio_prefix)),
            mode,
            aspect,
            &recents,
            ratio_open,
            ratio_bounds,
            cx,
        ))
        .when(custom_active, |row| {
            row.child(divider()).child(crop_custom_fields(
                aspect,
                edit.as_deref(),
                edit_custom,
                field,
                cx,
            ))
        })
        .when(mode == crate::crop_aspect::CropMode::Size, |row| {
            row.child(divider()).child(crop_size_fields(
                &size_w,
                &size_h,
                unit,
                unit_open,
                edit.as_deref(),
                !edit_custom,
                field,
                unit_bounds,
                cx,
            ))
        })
        .child(divider())
        .child(option_checkbox_action(
            p.delete_id,
            p.delete_label,
            delete_checked,
            None,
            cx,
            |app, cx| app.toggle_crop_delete(cx),
        ))
        .child(option_checkbox_action(
            p.fill_id,
            p.fill_label,
            fill_checked,
            None,
            cx,
            |app, cx| app.toggle_crop_fill(cx),
        ))
        .child(crop_fill_swatch_group(fill_checked, bg_color, cx))
        .child(divider())
        .when(show_main_controls(), |row| {
            row.child(crop_straighten_control(state, false, cx))
                .child(crop_rotation_control(false, cx))
                .child(divider())
                .child(crop_guide_control(state, guides, false, cx))
                .child(divider())
                .child(crop_classic_toggle(
                    interaction == crate::crop_geometry::CropInteraction::Classic,
                    cx,
                ))
        })
        .child(divider())
        .child(cancel_button(cx))
        .child(apply_button(cx));
    if show_more_dropdown() && !show_main_controls() {
        *more = Some(more_dropdown_overflow(
            more_open,
            state,
            cx,
            gpui_kit::base::v_flex()
                .gap(px(ITEM_GAP))
                .child(crop_straighten_control(state, true, cx))
                .child(crop_angle_field(state, cx))
                .child(crop_rotation_control(true, cx))
                .child(crop_guide_control(state, guides, true, cx))
                .child(crop_classic_toggle(
                    interaction == crate::crop_geometry::CropInteraction::Classic,
                    cx,
                )),
        ));
    }
    row
}

fn crop_guide_control(
    state: &gpui_kit::Entity<AppState>,
    selected: crate::crop_geometry::CropGuides,
    full_width: bool,
    cx: &Context<crate::app::App>,
) -> impl IntoElement {
    use crate::crop_geometry::CropGuides;
    let label = format!(
        "{}: {}",
        String::from(t!("crop.guides")),
        String::from(t!(crop_guide_label_key(selected)))
    );
    let (open, bounds) = {
        let s = state.read(cx);
        (
            s.open_select == Some("crop-guide"),
            s.bounds.select_panel.clone(),
        )
    };
    let active = CropGuides::ALL
        .iter()
        .position(|guide| *guide == selected)
        .unwrap_or(0);
    let trigger = Button::new("crop-guide")
        .xsmall()
        .custom(
            ButtonCustomVariant::new(cx)
                .color(color::FIELD)
                .foreground(ZINC)
                .hover(color::FIELD)
                .active(color::FIELD),
        )
        .h(px(CTRL_H))
        .px(px(PILL_PX))
        .rounded(px(RADIUS_SM))
        .border_1()
        .border_color(color::BORDER)
        .bg(color::FIELD)
        .text_color(ZINC)
        .label(label.clone())
        .accessibility_label(label)
        .when(full_width, |button| button.w_full())
        .on_click(
            cx.listener(move |app, _: &gpui_kit::ClickEvent, window, cx| {
                app.toggle_select("crop-guide", active, CropGuides::ALL.len(), window, cx);
            }),
        );
    let mut wrapper = div().relative().flex_shrink_0().child(trigger);
    if open {
        let options: Vec<String> = CropGuides::ALL
            .iter()
            .map(|guide| String::from(t!(crop_guide_label_key(*guide))))
            .collect();
        wrapper = wrapper.child(gpui_kit::deferred(SelectPanelSurface::new(
            super::super::controls::floating_options_panel(
                "crop-guide",
                &options,
                active,
                CTRL_H + 4.0,
                0.0,
                140.0,
                cx,
            ),
            bounds,
        )));
    }
    wrapper
}

fn crop_guide_label_key(guide: crate::crop_geometry::CropGuides) -> &'static str {
    match guide {
        crate::crop_geometry::CropGuides::None => "crop.guidesNone",
        crate::crop_geometry::CropGuides::Thirds => "crop.guidesThirds",
        crate::crop_geometry::CropGuides::Grid => "crop.guidesGrid",
        crate::crop_geometry::CropGuides::Diagonal => "crop.guidesDiagonal",
        crate::crop_geometry::CropGuides::Golden => "crop.guidesGolden",
    }
}

fn crop_classic_toggle(
    checked: bool,
    cx: &Context<crate::app::App>,
) -> gpui_kit::component::checkbox::Checkbox {
    gpui_kit::component::checkbox::Checkbox::new("crop-classic")
        .small()
        .checked(checked)
        .label(String::from(t!("crop.classicCrop")))
        .tooltip(String::from(t!("tools.options.classicCropTip")))
        .on_change(cx.listener(|app, checked, _window, cx| {
            app.set_crop_interaction(
                if *checked {
                    crate::crop_geometry::CropInteraction::Classic
                } else {
                    crate::crop_geometry::CropInteraction::Modern
                },
                cx,
            );
        }))
}

fn crop_straighten_control(
    state: &gpui_kit::Entity<AppState>,
    full_width: bool,
    cx: &Context<crate::app::App>,
) -> impl IntoElement {
    let (rotation, bounds, capture, focus) = {
        let s = state.read(cx);
        (
            s.crop.rotation,
            s.bounds.crop_straighten_slider.clone(),
            s.bounds.slider_capture.clone(),
            s.slider_focus_for(crate::state::SliderTarget::CropStraighten),
        )
    };
    let position = (((rotation + 45.0) / 90.0).clamp(0.0, 1.0) * 100.0) as f32;
    let fill = (rotation / 45.0 * 100.0) as f32;
    let app = cx.entity().downgrade();
    let track = h_flex()
        .id("opt-crop-straighten")
        .test_support()
        .relative()
        .h(px(18.0))
        .when(full_width, |track| track.flex_1().min_w(px(0.0)))
        .when(!full_width, |track| track.w(px(88.0)).flex_shrink_0())
        .items_center()
        .role(gpui_kit::Role::Slider)
        .aria_label(String::from(t!("crop.straighten")))
        .aria_numeric_value(rotation)
        .aria_numeric_value_step(0.1)
        .aria_min_numeric_value(-45.0)
        .aria_max_numeric_value(45.0)
        .on_a11y_action(gpui_kit::AccessibleAction::Increment, {
            let app = app.clone();
            move |_, _, cx| {
                if let Some(app) = app.upgrade() {
                    app.update(cx, |app, cx| app.nudge_crop_rotation(0.1, cx));
                }
            }
        })
        .on_a11y_action(gpui_kit::AccessibleAction::Decrement, {
            let app = app.clone();
            move |_, _, cx| {
                if let Some(app) = app.upgrade() {
                    app.update(cx, |app, cx| app.nudge_crop_rotation(-0.1, cx));
                }
            }
        })
        .child(crate::components::ui::slider(
            position,
            Some(fill),
            crate::components::ui::SliderKind::Straighten,
            true,
        ));
    let track = super::super::slider_surface::track_focus_and_keys(
        track,
        &focus,
        crate::state::SliderTarget::CropStraighten,
        cx,
    );
    let slider = super::super::slider_surface::BarSliderSurface::new(
        track,
        cx.entity().downgrade(),
        crate::state::SliderTarget::CropStraighten,
        bounds,
        capture,
        focus,
    );
    let value = div()
        .id("opt-crop-straighten-value")
        .w(px(34.0))
        .text_size(px(TEXT_XS))
        .text_color(ZINC)
        .child(format!("{rotation:.1}°"));

    if full_width {
        gpui_kit::base::v_flex()
            .gap(px(PILL_PX))
            .child(overflow_caption(&String::from(t!("crop.straighten"))))
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .gap(px(ITEM_GAP))
                    .child(slider)
                    .child(value),
            )
    } else {
        h_flex()
            .items_center()
            .gap(px(ITEM_GAP))
            .child(
                div()
                    .text_size(px(TEXT_XS))
                    .text_color(ZINC)
                    .child(String::from(t!("crop.straighten"))),
            )
            .child(slider)
            .child(value)
    }
}

fn crop_angle_field(
    state: &gpui_kit::Entity<AppState>,
    cx: &Context<crate::app::App>,
) -> impl IntoElement {
    let (rotation, editing, focus) = {
        let s = state.read(cx);
        (
            s.crop.rotation,
            s.num_field
                .as_ref()
                .filter(|field| field.id == "opt-crop-angle")
                .map(|field| field.buffer.clone()),
            s.num_field_focus_for("opt-crop-angle"),
        )
    };
    let label = String::from(t!("crop.angle"));
    let value = format!("{rotation:.1}");
    crate::components::ui::live_num_field(
        "opt-crop-angle",
        Some(&label),
        &value,
        Some("°"),
        editing.as_deref(),
        focus,
        crate::app::num_field::begin_crop_angle_field,
        cx,
    )
}

fn crop_rotation_control(full_width: bool, cx: &Context<crate::app::App>) -> gpui_kit::Div {
    let buttons = h_flex()
        .items_center()
        .gap(px(1.0))
        .when(full_width, |row| row.w_full())
        .child(crop_rotation_button(
            "opt-crop-rotate-ccw",
            icons::ROTATE_CCW,
            "tools.options.rotate90CCW",
            -90.0,
            full_width,
            cx,
        ))
        .child(crop_rotation_button(
            "opt-crop-rotate-cw",
            icons::ROTATE_CW,
            "tools.options.rotate90CW",
            90.0,
            full_width,
            cx,
        ));

    if full_width {
        gpui_kit::base::v_flex()
            .gap(px(PILL_PX))
            .child(overflow_caption(&String::from(t!("properties.rotation"))))
            .child(overflow_group_row().w_full().child(buttons))
    } else {
        buttons
    }
}

fn crop_rotation_button(
    id: &'static str,
    icon: &'static [u8],
    label_key: &'static str,
    delta: f64,
    full_width: bool,
    cx: &Context<crate::app::App>,
) -> Button {
    let label = String::from(t!(label_key));
    let mut button = Button::new(id)
        .xsmall()
        .custom(
            ButtonCustomVariant::new(cx)
                .color(color::FIELD)
                .foreground(ZINC)
                .hover(color::FIELD)
                .active(color::FIELD),
        )
        .h(px(if full_width { 26.0 } else { CTRL_H }))
        .child(
            Icon::default()
                .data(icons::with_stroke(icon, STROKE_PILL))
                .size(px(ICON_MD))
                .text_color(ZINC),
        )
        .accessibility_label(label.clone())
        .tooltip(label)
        .on_click(
            cx.listener(move |app, _: &gpui_kit::ClickEvent, _window, cx| {
                app.rotate_crop_by(delta, cx);
            }),
        );
    if full_width {
        button = button.flex_1();
    } else {
        button = button.w(px(BTN));
    }
    button
}

/// The `Aspect Ratio` button plus its inline list: lock the current
/// shape, the three recents, Free / Custom / Size, then the preset list.
pub(super) fn crop_ratio_control(
    prefix: &str,
    mode: crate::crop_aspect::CropMode,
    aspect: Option<(u32, u32)>,
    recents: &[(u32, u32)],
    open: bool,
    bounds: std::rc::Rc<std::cell::Cell<Option<gpui_kit::Bounds<gpui_kit::Pixels>>>>,
    cx: &Context<crate::app::App>,
) -> impl IntoElement {
    use crate::crop_aspect::ratio_label;

    let trigger = h_flex()
        .id("crop-ratio")
        .test_support()
        .h(px(CTRL_H))
        .flex_shrink_0()
        .items_center()
        .gap(px(GAP))
        .rounded(px(RADIUS))
        .border_1()
        .border_color(color::BORDER)
        .bg(color::FIELD)
        .px(px(PILL_PX))
        .text_size(px(TEXT_SM))
        .font_weight(FontWeight(500.))
        .on_click(cx.listener(|app, _: &gpui_kit::ClickEvent, _window, cx| {
            cx.stop_propagation();
            app.toggle_crop_ratio(cx);
        }))
        .child(
            h_flex()
                .child(div().text_color(ZINC).child(format!("{prefix}: ")))
                .child(
                    div()
                        .font_weight(FontWeight(600.))
                        .text_color(color::WHITE)
                        .child(ratio_label(mode, aspect)),
                )
                .child(
                    Icon::default()
                        .data(icons::with_stroke(icons::CHEVRON_DOWN, 1.75))
                        .size(px(ICON_SM))
                        .text_color(ZINC),
                ),
        );

    let panel = crop_ratio_list(mode, aspect, recents, cx);

    div()
        .relative()
        .flex_shrink_0()
        .child(trigger)
        .when(open, |el| {
            el.child(gpui_kit::deferred(
                div()
                    .absolute()
                    .top(px(CTRL_H + 6.0))
                    .left(px(0.0))
                    .child(SelectPanelSurface::new(panel, bounds)),
            ))
        })
}

pub(super) fn crop_ratio_list(
    mode: crate::crop_aspect::CropMode,
    aspect: Option<(u32, u32)>,
    recents: &[(u32, u32)],
    cx: &Context<crate::app::App>,
) -> impl IntoElement {
    use crate::crop_aspect::{CROP_PRESETS, CropMode};
    let custom_active = mode == CropMode::Ratio
        && aspect.is_some_and(|a| !CROP_PRESETS.iter().any(|(p, _)| *p == a));
    let mut panel = gpui_kit::base::v_flex()
        .id("crop-ratio-list")
        .test_support()
        .w(px(160.0))
        .rounded(px(6.0))
        .border_1()
        .border_color(color::BORDER)
        .bg(color::PANEL)
        .py(px(4.0))
        .occlude()
        .max_h(px(300.0))
        .overflow_y_scroll()
        .child(crop_ratio_action_row(
            "crop-ratio-lock",
            Some(icons::LOCK),
            "Lock Current Shape",
            false,
            mode == CropMode::Free,
            cx.listener(|app, _: &gpui_kit::ClickEvent, _window, cx| {
                cx.stop_propagation();
                app.crop_lock_shape(cx);
            }),
        ))
        .child(crop_ratio_divider());
    if !recents.is_empty() {
        panel = panel.child(crop_ratio_caption(&String::from(t!("common.recents"))));
        for (index, recent) in recents.iter().enumerate() {
            let value = *recent;
            panel = panel.child(crop_ratio_action_row(
                &format!("crop-ratio-recent-{index}"),
                None,
                &format!("{}:{}", value.0, value.1),
                false,
                true,
                cx.listener(move |app, _: &gpui_kit::ClickEvent, _window, cx| {
                    cx.stop_propagation();
                    app.crop_choose_ratio(value, cx);
                }),
            ));
        }
        panel = panel.child(crop_ratio_divider());
    }
    panel = panel
        .child(crop_ratio_action_row(
            "crop-ratio-free",
            None,
            "Free",
            mode == CropMode::Free,
            true,
            cx.listener(|app, _: &gpui_kit::ClickEvent, _window, cx| {
                cx.stop_propagation();
                app.crop_choose_free(cx);
            }),
        ))
        .child(crop_ratio_action_row(
            "crop-ratio-custom",
            None,
            "Custom...",
            custom_active,
            true,
            cx.listener(|app, _: &gpui_kit::ClickEvent, _window, cx| {
                cx.stop_propagation();
                app.crop_choose_custom(cx);
            }),
        ))
        .child(crop_ratio_action_row(
            "crop-ratio-size",
            None,
            "Size",
            mode == CropMode::Size,
            true,
            cx.listener(|app, _: &gpui_kit::ClickEvent, _window, cx| {
                cx.stop_propagation();
                app.crop_choose_size(cx);
            }),
        ))
        .child(crop_ratio_divider())
        .child(crop_ratio_caption("Presets")); // i18n-exempt: fixed section caption, not in catalog
    for (index, (preset, label)) in CROP_PRESETS.iter().enumerate() {
        let value = *preset;
        panel = panel.child(crop_ratio_preset_row(
            &format!("crop-ratio-preset-{index}"),
            label,
            mode == CropMode::Ratio && aspect == Some(value),
            cx.listener(move |app, _: &gpui_kit::ClickEvent, _window, cx| {
                cx.stop_propagation();
                app.crop_choose_ratio(value, cx);
            }),
        ));
    }
    panel
}

pub(super) fn crop_ratio_divider() -> impl IntoElement {
    div().w_full().h(px(1.0)).my(px(4.0)).bg(color::DIVIDER)
}

pub(super) fn crop_ratio_caption(label: &str) -> impl IntoElement {
    div()
        .px(px(12.0))
        .py(px(2.0))
        .text_size(px(9.0))
        .font_weight(FontWeight(700.))
        .text_color(color::TEXT_DIM)
        .child(label.to_uppercase())
}

#[allow(clippy::too_many_arguments)] // id, icon, label, tone, gate and listener are one row record
pub(super) fn crop_ratio_action_row(
    id: &str,
    icon: Option<&'static [u8]>,
    label: &str,
    active: bool,
    enabled: bool,
    listener: impl Fn(&gpui_kit::ClickEvent, &mut gpui_kit::Window, &mut gpui_kit::App) + 'static,
) -> impl IntoElement {
    let mut row = h_flex()
        .id(id.to_string())
        .test_support()
        .w_full()
        .items_center()
        .gap(px(GAP))
        .px(px(12.0))
        .py(px(6.0))
        .text_size(px(11.5))
        .text_color(if active { color::WHITE } else { ZINC })
        .font_weight(if active {
            FontWeight(600.)
        } else {
            FontWeight(400.)
        })
        .when(active, |el| {
            el.border_l(px(2.0))
                .border_color(color::BORDER)
                .bg(color::ACCENT.opacity(0.2))
        });
    if let Some(icon) = icon {
        row = row.child(
            Icon::default()
                .data(icon)
                .size(px(ICON_SM))
                .text_color(if active { color::ACCENT } else { ZINC }),
        );
    }
    row = row.child(div().child(label.to_string()));
    if enabled {
        row.hover(|style| style.bg(crate::components::ui::MENU_ROW_HOVER_FILL))
            .active(|style| style.bg(crate::components::ui::MENU_ROW_HOVER_FILL))
            .on_click(listener)
    } else {
        row.opacity(0.4)
    }
}

pub(super) fn crop_ratio_preset_row(
    id: &str,
    label: &str,
    active: bool,
    listener: impl Fn(&gpui_kit::ClickEvent, &mut gpui_kit::Window, &mut gpui_kit::App) + 'static,
) -> impl IntoElement {
    h_flex()
        .id(id.to_string())
        .test_support()
        .w_full()
        .items_center()
        .justify_between()
        .px(px(12.0))
        .py(px(6.0))
        .text_size(px(11.5))
        .text_color(if active { color::ACCENT } else { color::TEXT })
        .font_weight(if active {
            FontWeight(500.)
        } else {
            FontWeight(400.)
        })
        .hover(|style| style.bg(crate::components::ui::MENU_ROW_HOVER_FILL))
        .active(|style| style.bg(crate::components::ui::MENU_ROW_HOVER_FILL))
        .on_click(listener)
        .child(label.to_string())
        .when(active, |row| {
            row.child(
                Icon::default()
                    .data(icons::CHECK)
                    .size(px(ICON_SM))
                    .text_color(color::ACCENT),
            )
        })
}

/// The crop bar's custom ratio fields: two integer W/H fields.
pub(super) fn crop_custom_fields(
    aspect: Option<(u32, u32)>,
    edit: Option<&str>,
    editing_custom: bool,
    field: usize,
    cx: &Context<crate::app::App>,
) -> Div {
    let (w, h) = aspect.unwrap_or((1, 1));
    let w_text = if editing_custom && edit.is_some() && field == 0 {
        edit.unwrap_or("").to_string()
    } else {
        w.to_string()
    };
    let h_text = if editing_custom && edit.is_some() && field == 1 {
        edit.unwrap_or("").to_string()
    } else {
        h.to_string()
    };
    h_flex()
        .flex_shrink_0()
        .gap(px(GAP))
        .child(crop_edit_field(
            "crop-custom-w",
            "W",
            &w_text,
            "",
            cx,
            0,
            true,
        ))
        .child(crop_edit_field(
            "crop-custom-h",
            "H",
            &h_text,
            "",
            cx,
            1,
            true,
        ))
}

/// The Size fields: W/H with the unit as suffix, a swap button and the unit
/// list (expanded inline, like the language list in Settings).
// Separate field and geometry inputs mirror the two rendered size fields.
#[allow(clippy::too_many_arguments)]
pub(super) fn crop_size_fields(
    w: &str,
    h: &str,
    unit: crate::crop_aspect::CropSizeUnit,
    unit_open: bool,
    edit: Option<&str>,
    editing_size: bool,
    field: usize,
    bounds: std::rc::Rc<std::cell::Cell<Option<gpui_kit::Bounds<gpui_kit::Pixels>>>>,
    cx: &Context<crate::app::App>,
) -> impl IntoElement {
    let w_text = if editing_size && edit.is_some() && field == 0 {
        edit.unwrap_or("").to_string()
    } else {
        w.to_string()
    };
    let h_text = if editing_size && edit.is_some() && field == 1 {
        edit.unwrap_or("").to_string()
    } else {
        h.to_string()
    };
    let suffix = unit.label();
    div().flex_shrink_0().child(
        h_flex()
            .gap(px(GAP))
            .child(crop_edit_field(
                "crop-size-w",
                "W",
                &w_text,
                suffix,
                cx,
                0,
                false,
            ))
            .child(
                div()
                    .id("crop-size-swap")
                    .test_support()
                    .h(px(CTRL_H))
                    .w(px(CTRL_H))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(RADIUS))
                    .on_click(cx.listener(|app, _: &gpui_kit::ClickEvent, _window, cx| {
                        cx.stop_propagation();
                        app.crop_swap_size(cx);
                    }))
                    .child(
                        Icon::default()
                            .data(icons::SWAP)
                            .size(px(12.0))
                            .text_color(color::ICON),
                    ),
            )
            .child(crop_edit_field(
                "crop-size-h",
                "H",
                &h_text,
                suffix,
                cx,
                1,
                false,
            ))
            .child(
                div()
                    .relative()
                    .flex_shrink_0()
                    .child(
                        h_flex()
                            .id("crop-size-unit")
                            .test_support()
                            .h(px(CTRL_H))
                            .flex_shrink_0()
                            .items_center()
                            .gap(px(GAP))
                            .rounded(px(RADIUS))
                            .border_1()
                            .border_color(color::BORDER)
                            .bg(color::FIELD)
                            .px(px(PILL_PX))
                            .text_size(px(TEXT_SM))
                            .font_weight(FontWeight(600.))
                            .text_color(color::WHITE)
                            .on_click(cx.listener(|app, _: &gpui_kit::ClickEvent, _window, cx| {
                                cx.stop_propagation();
                                app.toggle_crop_unit(cx);
                            }))
                            .child(unit.label().to_string()),
                    )
                    .when(unit_open, |el| {
                        el.child(gpui_kit::deferred(
                            div()
                                .absolute()
                                .top(px(CTRL_H + 4.0))
                                .left(px(0.0))
                                .child(SelectPanelSurface::new(crop_unit_list(unit, cx), bounds)),
                        ))
                    }),
            ),
    )
}

pub(super) fn crop_edit_field(
    id: &str,
    label: &str,
    value: &str,
    suffix: &str,
    cx: &Context<crate::app::App>,
    field: usize,
    custom: bool,
) -> impl IntoElement {
    let mut el = h_flex()
        .id(id.to_string())
        .test_support()
        .h(px(CTRL_H))
        .flex_shrink_0()
        .items_center()
        .gap(px(GAP))
        .rounded(px(RADIUS))
        .border_1()
        .border_color(color::BORDER)
        .bg(color::FIELD)
        .px(px(PILL_PX))
        .text_size(px(TEXT_SM))
        .on_click(
            cx.listener(move |app, _: &gpui_kit::ClickEvent, _window, cx| {
                cx.stop_propagation();
                app.crop_begin_edit(field, custom, cx);
            }),
        )
        .child(div().text_color(ZINC).child(label.to_string()))
        .child(
            div()
                .font_weight(FontWeight(600.))
                .text_color(color::WHITE)
                .child(value.to_string()),
        );
    if !suffix.is_empty() {
        el = el.child(div().text_color(ZINC).child(suffix.to_string()));
    }
    el
}

pub(super) fn crop_unit_list(
    unit: crate::crop_aspect::CropSizeUnit,
    cx: &Context<crate::app::App>,
) -> impl IntoElement {
    let mut list = gpui_kit::base::v_flex()
        .id("crop-size-unit-list")
        .test_support()
        .w(px(64.0))
        .rounded(px(6.0))
        .border_1()
        .border_color(color::BORDER)
        .bg(color::PANEL)
        .py(px(4.0))
        .occlude();
    for candidate in crate::crop_aspect::CropSizeUnit::ALL {
        list = list.child(crop_ratio_preset_row(
            &format!("crop-size-unit-{}", candidate.label()),
            candidate.label(),
            candidate == unit,
            cx.listener(move |app, _: &gpui_kit::ClickEvent, _window, cx| {
                cx.stop_propagation();
                app.crop_set_size_unit(candidate, cx);
            }),
        ));
    }
    list
}
