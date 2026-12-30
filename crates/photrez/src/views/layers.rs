use crate::app::{BLEND_MODES, blend_label};
use crate::components::ui;
use crate::i18n::t;
use crate::icons;
use crate::state::{AppState, LayerFlags, LayerRow};
use crate::tokens::color;
use crate::views::option_bar::controls::{floating_options_panel, tooltip};
use crate::views::option_bar::slider_surface::BarSliderSurface;

use photrez_core::protocol::LockKind;

use gpui_kit::base::{h_flex, v_flex};
use gpui_kit::component::Icon;
use gpui_kit::prelude::*;
use gpui_kit::{Context, Div, Entity, FontWeight, Hsla, Point, TestSupportExt, Window, div, px};

/// Measured baseline height above the Navigator at 1366x820: 527px.
#[expect(
    dead_code,
    reason = "documents baseline geometry; root is flex_1 and absorbs window height"
)]
const PANEL_H: f32 = 527.0;

const PAD_X: f32 = 14.0;

const PAD_T: f32 = 12.0;

const GAP_2: f32 = 8.0;
const GAP_4: f32 = 16.0;
const ROW_GAP: f32 = 10.0;

const SELECT_H: f32 = 26.0;
const SELECT_W: f32 = 120.0;

const LOCK_BOX: f32 = 22.0;
const LOCK_ICON: f32 = 15.0;
const LOCK_GAP: f32 = 10.0;

const ROW_H: f32 = 50.0;

const THUMB: f32 = 34.0;

/// Mean of the 6px cells' rgba(255,255,255,0.05) and rgba(255,255,255,0.1) tones; GPUI's checkerboard accepts only one colour.
const CHECKER_MEAN: Hsla = Hsla {
    h: 0.0,
    s: 0.0,
    l: 0.208,
    a: 1.0,
};

const R4: f32 = 4.0;
const R3: f32 = 3.0;

/// The Opacity trigger's height, matching the blend select's inner control.
const OPACITY_TRIGGER_H: f32 = 24.0;

const SELECT_TEXT: f32 = 11.0;

const TEXT_12: f32 = 12.0;

const ROW_TEXT: f32 = 12.5;

const FOOT_GAP: f32 = 12.0;

const FOOT_PAD_X: f32 = 12.0;

const FOOT_PAD_Y: f32 = 7.0;

const FOOT_BTN: f32 = 24.0;
const FOOT_ICON: f32 = 17.0;

/// Footer SVGs need a 1.75px stroke because icon constants use different defaults.
const STROKE: f32 = 1.75;

// Delete sits at 1333..1349; the other icons start at 1122, 1159, 1196, and 1233.
pub struct FooterIcon {
    pub svg: &'static [u8],
    pub trailing: bool,
}

pub const FOOTER_ICONS: &[FooterIcon] = &[
    FooterIcon {
        svg: icons::PLUS,
        trailing: false,
    },
    FooterIcon {
        svg: icons::COPY,
        trailing: false,
    },
    FooterIcon {
        svg: icons::MERGE_DOWN,
        trailing: false,
    },
    FooterIcon {
        svg: icons::FLATTEN,
        trailing: false,
    },
    FooterIcon {
        svg: icons::TRASH,
        trailing: true,
    },
];

pub fn render(
    state: &Entity<AppState>,
    layer_thumbs: &[Option<std::sync::Arc<gpui_kit::RenderImage>>],
    cx: &Context<crate::app::App>,
) -> impl IntoElement {
    // Clone this frame's state so its event handlers can update the entity.
    let (layers, selected, selected_layers, flags) = {
        let s = state.read(cx);
        (
            s.layers.clone(),
            s.selected_layer,
            s.selected_layers.clone(),
            s.layer_flags.clone(),
        )
    };
    let active = layers
        .iter()
        .zip(flags.iter())
        .find(|(row, _)| row.id == selected && selected_layers.contains(&row.id))
        .and_then(|(row, flags)| row.core_id.clone().map(|id| (id, *flags)));
    v_flex()
        .w_full()
        .flex_1()
        .min_h(px(0.0))
        .overflow_hidden()
        .bg(color::PANEL)
        .child(blend_header(state, cx))
        .child(lock_header(active.as_ref(), state, cx))
        .child(layer_list(
            &layers,
            &flags,
            &selected_layers,
            selected,
            layer_thumbs,
            state,
            cx,
        ))
        .child(actions_footer(
            &layers,
            selected,
            &selected_layers,
            &flags,
            state,
            cx,
        ))
}

/// Shared 50% disabled opacity for the Layers and Navigator controls.
pub(crate) fn disabled_row_opacity() -> f32 {
    0.5
}

fn blend_header(state: &Entity<AppState>, cx: &Context<crate::app::App>) -> Div {
    let (blend, opacity, active_document, selected_locked) = {
        let s = state.read(cx);
        let selected_locked = s
            .layers
            .iter()
            .zip(s.layer_flags.iter())
            .find(|(row, _)| row.id == s.selected_layer && s.selected_layers.contains(&row.id))
            .is_some_and(|(_, flags)| flags.locked);
        (
            s.layer_blend.clone(),
            s.layer_opacity,
            !s.layers.is_empty() && !s.selected_layers.is_empty(),
            selected_locked,
        )
    };
    let editable = active_document && !selected_locked;
    let mut row = h_flex()
        .w_full()
        .flex_shrink_0()
        .items_center()
        .gap(px(GAP_2))
        .px(px(PAD_X))
        .pt(px(PAD_T))
        .child(blend_select(blend, editable, state, cx))
        .child(opacity_control(opacity, editable, state, cx));
    if !active_document {
        row = row.opacity(disabled_row_opacity());
    }
    row
}

/// The `Opacity 100% ▾` trigger and its right-aligned floating slider popover.
fn opacity_control(
    opacity: f64,
    editable: bool,
    state: &Entity<AppState>,
    cx: &Context<crate::app::App>,
) -> impl IntoElement {
    let open = state.read(cx).layers_opacity_open;
    let percent = (opacity * 100.0).round() as i32;
    let mut trigger = h_flex()
        .id("layer-opacity-trigger")
        .test_support()
        .h(px(OPACITY_TRIGGER_H))
        .items_center()
        .gap(px(4.0))
        .px(px(6.0))
        .rounded(px(R4))
        .text_size(px(TEXT_12))
        .font_family(ui::FONT_UI)
        .text_color(color::TEXT_DIM);
    if editable {
        trigger = trigger
            .hover(|style| style.bg(ui::HOVER_FILL).text_color(color::TEXT))
            .on_click(cx.listener(|app, _: &gpui_kit::ClickEvent, window, cx| {
                cx.stop_propagation();
                app.toggle_layers_opacity(window, cx);
            }));
    }
    trigger = trigger
        .child(t("tools.options.opacity").to_string())
        .child(
            // Fixed width keeps a shrinking percentage from sliding the popover mid-drag.
            div()
                .w(px(32.0))
                .flex_none()
                .text_right()
                .font_family(ui::FONT_MONO)
                .text_color(color::TEXT)
                .child(format!("{percent}%")),
        )
        .child(
            Icon::default()
                .data(icons::CHEVRON_DOWN)
                .size(px(10.0))
                .text_color(color::FIELD_CAPTION),
        );
    let mut wrapper = div().relative().ml_auto().child(trigger);
    if editable && open {
        wrapper = wrapper.child(gpui_kit::deferred(
            crate::views::option_bar::SelectPanelSurface::new(
                opacity_popover(opacity, state, cx),
                state.read(cx).bounds.layers_opacity_panel.clone(),
            ),
        ));
    }
    wrapper
}

fn opacity_popover(
    opacity: f64,
    state: &Entity<AppState>,
    cx: &Context<crate::app::App>,
) -> impl IntoElement {
    let percent = (opacity * 100.0).round() as f32;
    let (bounds, capture, focus) = {
        let s = state.read(cx);
        (
            s.bounds.layers_opacity_slider.clone(),
            s.bounds.slider_capture.clone(),
            s.slider_focus_for(crate::state::SliderTarget::LayersHeaderOpacity),
        )
    };
    let editing = state
        .read(cx)
        .num_field
        .clone()
        .filter(|field| field.id == "layers-opacity")
        .map(|field| field.edit);
    let badge_child = match editing {
        Some(buffer) => crate::text_edit::inline_text_view(
            crate::text_edit::ActiveTextTarget::NumField("layers-opacity"),
            &buffer,
            crate::text_edit::InlineTextStyle {
                font_family: ui::FONT_MONO,
                font_size: 11.0,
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
            .child(format!("{percent:.0}"))
            .into_any_element(),
    };
    let badge_focus = state.read(cx).num_field_focus_for("layers-opacity");
    let mut badge = div()
        .id("layer-opacity-value")
        .test_support()
        .h(px(18.0))
        .min_w(px(28.0))
        .px(px(4.0))
        .overflow_hidden()
        .flex()
        .items_center()
        .rounded(px(R3))
        .font_family(ui::FONT_MONO)
        .text_size(px(11.0))
        .text_color(color::TEXT)
        .cursor(gpui_kit::CursorStyle::IBeam)
        .hover(|style| style.bg(ui::HOVER_FILL))
        .on_click(
            cx.listener(|app, event: &gpui_kit::ClickEvent, window, cx| {
                cx.stop_propagation();
                if event.is_keyboard() {
                    return;
                }
                let value = (app.state.read(cx).layer_opacity * 100.0).round();
                app.begin_num_field("layers-opacity", value, window, cx);
            }),
        )
        .child(badge_child);
    if let Some(handle) = badge_focus {
        badge = ui::tabbable_focus(badge, &handle)
            .key_context("NumField")
            .on_key_down(
                cx.listener(|app, event: &gpui_kit::KeyDownEvent, window, cx| {
                    app.num_field_key_in_row(
                        "layers-opacity",
                        event,
                        window,
                        |app, window, cx| {
                            let value = (app.state.read(cx).layer_opacity * 100.0).round();
                            app.begin_num_field("layers-opacity", value, window, cx);
                        },
                        cx,
                    );
                }),
            );
    }
    let track = div()
        .id("layer-opacity-slider")
        .test_support()
        .w_full()
        .h(px(18.0))
        .aria_label(t("tools.options.opacity").to_string());
    let track = crate::views::option_bar::slider_surface::track_focus_and_keys(
        track,
        &focus,
        crate::state::SliderTarget::LayersHeaderOpacity,
        cx,
    );
    let track = track.child(BarSliderSurface::new(
        ui::slider(percent, None, ui::SliderKind::Alpha, true),
        cx.entity().downgrade(),
        crate::state::SliderTarget::LayersHeaderOpacity,
        bounds,
        capture,
        focus,
    ));
    v_flex()
        .id("layer-opacity-popover")
        .test_support()
        .absolute()
        .top(px(OPACITY_TRIGGER_H + 4.0))
        .right(px(0.0))
        .w(px(188.0))
        .p(px(10.0))
        .gap(px(8.0))
        .rounded(px(6.0))
        .border_1()
        .border_color(color::FIELD_BORDER)
        .bg(color::PANEL)
        .occlude()
        .shadow(ui::shadow_popover())
        .on_click(cx.listener(|_, _, _, cx| cx.stop_propagation()))
        .child(
            h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(color::TEXT_DIM)
                        .child(t("tools.options.opacity").to_string()),
                )
                .child(
                    h_flex().items_center().gap(px(2.0)).child(badge).child(
                        div()
                            .text_size(px(11.0))
                            .font_family(ui::FONT_MONO)
                            .text_color(color::TEXT_DIM)
                            .child("%"),
                    ),
                ),
        )
        .child(track)
}

/// Enabled controls open the shared dropdown; disabled controls keep their chrome but do not accept clicks.
fn blend_select(
    label: String,
    enabled: bool,
    state: &Entity<AppState>,
    cx: &Context<crate::app::App>,
) -> impl IntoElement {
    let open = state.read(cx).open_select == Some("layer-blend");
    let active = BLEND_MODES
        .iter()
        .position(|mode| blend_label(mode) == label)
        .unwrap_or(0);
    let current_label = label.clone();
    let mut select = h_flex()
        .id("layer-blend-cycle")
        .test_support()
        .w(px(SELECT_W))
        .h(px(SELECT_H))
        .flex_shrink_0()
        .items_center()
        .justify_between()
        .rounded(px(R4))
        .border(px(1.0))
        .border_color(color::FIELD_BORDER)
        .bg(color::FIELD)
        .px(px(GAP_2));
    if enabled {
        select = select.on_click(
            cx.listener(move |app, _: &gpui_kit::ClickEvent, window, cx| {
                let active = BLEND_MODES
                    .iter()
                    .position(|mode| blend_label(mode) == current_label)
                    .unwrap_or(0);
                app.toggle_select("layer-blend", active, BLEND_MODES.len(), window, cx);
            }),
        );
    }
    let select = select
        // Same split as the status bar: the value is the text that gives way,
        // the chevron is the mark that stays whole.
        .child(ui::clip(
            div()
                .text_size(px(SELECT_TEXT))
                .font_family(ui::FONT_UI)
                .font_weight(FontWeight(600.))
                .text_color(color::TEXT)
                .child(label),
        ))
        .child(ui::pin(
            Icon::default()
                .data(icons::CHEVRON_DOWN)
                .size(px(12.0))
                .text_color(color::FIELD_CAPTION),
        ));
    let mut wrapper = div().relative().flex_shrink_0().child(select);
    if enabled && open {
        let options = BLEND_MODES
            .iter()
            .map(blend_label)
            .map(|label| label.to_string())
            .collect::<Vec<_>>();
        wrapper = wrapper.child(gpui_kit::deferred(
            crate::views::option_bar::SelectPanelSurface::new(
                floating_options_panel(
                    "layer-blend",
                    &options,
                    active,
                    SELECT_H + 4.0,
                    0.0,
                    SELECT_W,
                    cx,
                ),
                state.read(cx).bounds.select_panel.clone(),
            ),
        ));
    }
    wrapper
}

struct LockToggle {
    id: &'static str,
    svg: &'static [u8],
    kind: LockKind,
    locked: bool,
    /// Missing and Background layers disable all toggles; partial locks also need an unlocked base.
    disabled: bool,
    /// Partial locks use a 30% disabled opacity.
    dimmed: bool,
    text: String,
}

/// Missing and Background layers disable all toggles; partial locks require an unlocked base.
fn lock_toggles(flags: Option<crate::state::LayerFlags>) -> Vec<LockToggle> {
    let background = flags.is_some_and(|flags| flags.is_background);
    let base_locked = flags.is_some_and(|flags| flags.locked);
    let toggle = |id: &'static str,
                  svg: &'static [u8],
                  kind: LockKind,
                  locked: bool,
                  blocked: bool,
                  dimmed: bool,
                  locked_key: &str,
                  unlocked_key: &str| {
        LockToggle {
            id,
            svg,
            kind,
            locked,
            disabled: flags.is_none() || background || blocked,
            dimmed: dimmed && (flags.is_none() || background || blocked),
            text: if background {
                t("layers.renameToUnlock")
            } else if locked {
                t(locked_key)
            } else {
                t(unlocked_key)
            },
        }
    };
    vec![
        toggle(
            "base",
            if base_locked {
                icons::LOCK
            } else {
                icons::UNLOCK
            },
            LockKind::Base,
            base_locked,
            false,
            false,
            "layers.unlockLayer",
            "layers.lockLayer",
        ),
        toggle(
            "transparency",
            icons::LOCK_ALPHA,
            LockKind::Transparency,
            flags.is_some_and(|flags| flags.lock_transparency),
            base_locked,
            true,
            "layers.unlockTransparency",
            "layers.lockTransparency",
        ),
        toggle(
            "position",
            icons::MOVE,
            LockKind::Position,
            flags.is_some_and(|flags| flags.lock_position),
            base_locked,
            true,
            "layers.unlockPosition",
            "layers.lockPosition",
        ),
        toggle(
            "rotation",
            icons::ROTATE,
            LockKind::Rotation,
            flags.is_some_and(|flags| flags.lock_rotation),
            base_locked,
            true,
            "layers.unlockRotation",
            "layers.lockRotation",
        ),
    ]
}

/// Background layers cannot be locked; without a document, the row uses the shared disabled opacity.
fn lock_header(
    active: Option<&(String, crate::state::LayerFlags)>,
    state: &Entity<AppState>,
    cx: &Context<crate::app::App>,
) -> Div {
    let flags = active.map(|(_, flags)| *flags);
    let toggles = lock_toggles(flags);
    let active_document = !state.read(cx).layers.is_empty();
    let mut row = h_flex()
        .w_full()
        .flex_shrink_0()
        .items_center()
        .gap(px(GAP_4))
        .px(px(PAD_X))
        .py(px(PAD_T))
        .child(
            div()
                .text_size(px(TEXT_12))
                .font_family(ui::FONT_UI)
                .text_color(color::TEXT_DIM)
                .child(t("layers.lock")),
        )
        .child(
            h_flex()
                .items_center()
                .gap(px(LOCK_GAP))
                .children(toggles.into_iter().map(|spec| {
                    let core_id = active.map(|(id, _)| id.clone());
                    lock_button(spec, core_id, state, cx).into_any_element()
                })),
        );
    if !active_document {
        row = row.opacity(disabled_row_opacity());
    }
    row
}

fn lock_button(
    spec: LockToggle,
    core_id: Option<String>,
    state: &Entity<AppState>,
    cx: &Context<crate::app::App>,
) -> impl IntoElement {
    let locked = spec.locked;
    let mut button = div()
        .id(format!("layer-lock-header-{}", spec.id))
        .test_support()
        .w(px(LOCK_BOX))
        .h(px(LOCK_BOX))
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .rounded(px(R4))
        .text_color(if locked {
            color::ACCENT
        } else {
            color::TEXT_DIM
        })
        .child(Icon::default().data(spec.svg).size(px(LOCK_ICON)));
    if spec.disabled {
        if spec.dimmed {
            button = button.opacity(0.35);
        }
    } else {
        let kind = spec.kind;
        button = button
            .hover(move |s| {
                if locked {
                    s.bg(ui::HOVER_FILL)
                } else {
                    s.bg(ui::HOVER_FILL).text_color(color::TEXT)
                }
            })
            .active(|s| s.bg(ui::PRESS_FILL))
            .on_click(
                cx.listener(move |app, _: &gpui_kit::ClickEvent, _window, cx| {
                    if let Some(core_id) = core_id.clone() {
                        app.toggle_layer_lock(core_id, kind.clone(), cx);
                    }
                }),
            );
    }
    tooltip(
        state,
        format!("layer-lock-header-{}", spec.id),
        spec.text,
        None,
        cx,
        button,
    )
}

/// Stack actions need an active layer; merge-down needs a lower row, and delete refuses the last or Background layer.
fn actions_footer(
    layers: &[LayerRow],
    selected: u64,
    selected_layers: &[u64],
    flags: &[LayerFlags],
    state: &Entity<AppState>,
    cx: &Context<crate::app::App>,
) -> Div {
    let position = layers
        .iter()
        .position(|row| row.id == selected && selected_layers.contains(&row.id));
    let background = position
        .and_then(|index| flags.get(index).copied())
        .is_some_and(|flags| flags.is_background);
    let has_active = position.is_some();
    let at_bottom = position.is_none_or(|index| index + 1 >= layers.len());
    let single = layers.len() <= 1;
    let multi_selected = selected_layers.len() > 1;
    let can_delete = crate::views::menus::can_delete_selected_layers(state.read(cx));
    let states = footer_button_states(FooterButtonInputs {
        active_document: !layers.is_empty(),
        has_active,
        at_bottom,
        single,
        can_delete,
        multi_selected,
    });
    let texts = [
        t("layers.newLayer"),
        t("layers.duplicateLayer"),
        t("layers.mergeDown"),
        t("layers.flattenAll"),
        if background && !can_delete {
            t("layers.cannotDeleteBackground")
        } else {
            t("layers.deleteLayer")
        },
    ];

    let mut row = h_flex()
        .w_full()
        .flex_shrink_0()
        .items_center()
        .gap(px(FOOT_GAP))
        .px(px(FOOT_PAD_X))
        .py(px(FOOT_PAD_Y))
        .border_t(px(1.0))
        .border_color(color::BORDER)
        .bg(color::PANEL);
    if layers.is_empty() {
        row = row.opacity(disabled_row_opacity());
    }
    row.children(FOOTER_ICONS.iter().enumerate().map(|(index, fi)| {
        let FooterButtonState { clickable, dimmed } = states[index];
        let mut button = footer_icon(fi.svg)
            .id(format!("layer-action-{index}"))
            .test_support();
        if dimmed {
            button = button.opacity(0.35);
        }
        if clickable {
            button = button
                .hover(|s| s.bg(ui::HOVER_FILL).text_color(color::TEXT))
                .active(|s| s.bg(ui::PRESS_FILL))
                .on_click(cx.listener(
                    move |app: &mut crate::app::App, _: &gpui_kit::ClickEvent, _window, cx| {
                        match index {
                            0 => app.add_empty_layer(cx),
                            1 => {
                                let result = app.duplicate_selected_layer(cx);
                                app.report_layer_op_for_view(result, cx);
                            }
                            2 => {
                                let result = if app.selected_layer_count(cx) > 1 {
                                    app.merge_selected_layers(cx)
                                } else {
                                    app.merge_selected_layer_down(cx)
                                };
                                app.report_layer_op_for_view(result, cx);
                            }
                            3 => {
                                let result = app.flatten_document(cx);
                                app.report_layer_op_for_view(result, cx);
                            }
                            _ => app.delete_selected_layer(cx),
                        }
                    },
                ));
        }
        let tagged = tooltip(
            state,
            format!("layer-action-{index}"),
            texts[index].clone(),
            None,
            cx,
            button,
        );
        if fi.trailing {
            div().ml_auto().child(tagged).into_any_element()
        } else {
            tagged.into_any_element()
        }
    }))
}

struct FooterButtonInputs {
    active_document: bool,
    has_active: bool,
    at_bottom: bool,
    single: bool,
    can_delete: bool,
    multi_selected: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct FooterButtonState {
    clickable: bool,
    dimmed: bool,
}

/// New Layer needs a document; stack actions also have per-layer availability rules.
fn footer_button_states(inputs: FooterButtonInputs) -> [FooterButtonState; 5] {
    let can_stack = inputs.multi_selected || (inputs.has_active && !inputs.at_bottom);
    [
        FooterButtonState {
            clickable: inputs.active_document,
            dimmed: false,
        },
        FooterButtonState {
            clickable: inputs.has_active,
            dimmed: !inputs.has_active,
        },
        FooterButtonState {
            clickable: can_stack,
            dimmed: !can_stack,
        },
        FooterButtonState {
            clickable: !inputs.single,
            dimmed: inputs.single,
        },
        FooterButtonState {
            clickable: inputs.can_delete,
            dimmed: !inputs.can_delete,
        },
    ]
}

/// Footer SVGs use 17px glyphs inside 24px rounded hit boxes.
fn footer_icon(icon: &'static [u8]) -> Div {
    div()
        .w(px(FOOT_BTN))
        .h(px(FOOT_BTN))
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .rounded(px(R4))
        .text_color(color::ICON)
        .child(
            Icon::default()
                .data(icons::with_stroke(icon, STROKE))
                .size(px(FOOT_ICON)),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn footer_icons_match_the_pinned_glyphs() {
        assert_eq!(FOOTER_ICONS.len(), 5);
        assert_eq!(FOOTER_ICONS[0].svg, icons::PLUS);
        assert!(!FOOTER_ICONS[0].trailing);
        assert_eq!(FOOTER_ICONS[1].svg, icons::COPY);
        assert!(!FOOTER_ICONS[1].trailing);
        assert_eq!(FOOTER_ICONS[2].svg, icons::MERGE_DOWN);
        assert!(!FOOTER_ICONS[2].trailing);
        assert_eq!(FOOTER_ICONS[3].svg, icons::FLATTEN);
        assert!(!FOOTER_ICONS[3].trailing);
        assert_eq!(FOOTER_ICONS[4].svg, icons::TRASH);
        assert!(FOOTER_ICONS[4].trailing);
    }

    /// Row rules use the global border color (rgb(51,51,51)), not the 10% divider.
    #[test]
    fn layer_row_hairline_is_the_global_border_colour() {
        assert_eq!(
            rows::row_hairline_colour(),
            color::BORDER,
            "the row rule is the global border grey, not divider/10"
        );
    }

    /// A selected but inactive row uses the active fill at 70%; an unselected row has no fill.
    #[test]
    fn layer_row_fill_follows_the_three_pinned_branches() {
        assert_eq!(
            rows::row_fill(true, true),
            color::ROW_ACTIVE,
            "the active row keeps the full row fill"
        );
        let dimmed = rows::row_fill(false, true);
        assert_eq!(
            dimmed.a, 0.7,
            "a selected-but-inactive row takes the 70% tier"
        );
        assert_eq!(
            dimmed.l,
            color::ROW_ACTIVE.l,
            "the tier dims the same colour, it is not a second grey"
        );
        assert_eq!(
            rows::row_fill(false, false).a,
            0.0,
            "an unselected row draws no fill of its own"
        );
    }

    /// The hover fill is colorless white at 3%.
    #[test]
    fn layer_row_hover_is_three_percent_white() {
        let hover = rows::row_hover_fill();
        assert_eq!(hover.a, 0.03, "the row's hover fill is white at 3%");
        assert_eq!((hover.h, hover.s, hover.l), (0.0, 0.0, 1.0));
    }

    fn flags() -> crate::state::LayerFlags {
        crate::state::LayerFlags {
            visible: true,
            locked: false,
            has_adjustments: false,
            lock_transparency: false,
            lock_position: false,
            lock_rotation: false,
            is_background: false,
            is_text: false,
        }
    }

    #[test]
    fn lock_toggles_match_the_pinned_order_and_glyphs() {
        let toggles = lock_toggles(Some(flags()));
        let glyphs: Vec<&[u8]> = toggles.iter().map(|toggle| toggle.svg).collect();
        assert_eq!(
            glyphs,
            vec![icons::UNLOCK, icons::LOCK_ALPHA, icons::MOVE, icons::ROTATE]
        );
        let ids: Vec<&str> = toggles.iter().map(|toggle| toggle.id).collect();
        assert_eq!(ids, vec!["base", "transparency", "position", "rotation"]);
        assert!(toggles.iter().all(|toggle| !toggle.disabled));
        assert!(toggles.iter().all(|toggle| !toggle.locked));
        assert_eq!(toggles[0].text, t("layers.lockLayer"));
        assert_eq!(toggles[1].text, t("layers.lockTransparency"));
        assert_eq!(toggles[2].text, t("layers.lockPosition"));
        assert_eq!(toggles[3].text, t("layers.lockRotation"));
    }

    #[test]
    fn lock_toggles_follow_the_lock_state_and_disable_partials() {
        let unlocked = lock_toggles(Some(crate::state::LayerFlags {
            lock_transparency: true,
            ..flags()
        }));
        assert_eq!(unlocked[1].text, t("layers.unlockTransparency"));
        assert!(unlocked[1].locked);
        assert!(!unlocked[1].disabled);

        let locked = lock_toggles(Some(crate::state::LayerFlags {
            locked: true,
            ..flags()
        }));
        assert_eq!(locked[0].svg, icons::LOCK);
        assert_eq!(locked[0].text, t("layers.unlockLayer"));
        for toggle in &locked[1..] {
            assert!(toggle.disabled, "a base lock disables the partial toggles");
            assert!(toggle.dimmed, "the partial toggles dim while disabled");
        }

        let background = lock_toggles(Some(crate::state::LayerFlags {
            is_background: true,
            ..flags()
        }));
        assert!(background.iter().all(|toggle| toggle.disabled));
        assert!(
            background
                .iter()
                .all(|toggle| toggle.text == t("layers.renameToUnlock"))
        );

        let absent = lock_toggles(None);
        assert!(absent.iter().all(|toggle| toggle.disabled));
        assert_eq!(absent[0].text, t("layers.lockLayer"));
    }

    #[test]
    fn the_disabled_row_tier_is_fifty_percent() {
        assert_eq!(disabled_row_opacity(), 0.5);
    }

    #[test]
    fn footer_buttons_lose_their_clicks_while_no_document_is_open() {
        let states = footer_button_states(FooterButtonInputs {
            active_document: false,
            has_active: false,
            at_bottom: false,
            single: true,
            can_delete: false,
            multi_selected: false,
        });
        assert!(
            states.iter().all(|state| !state.clickable),
            "no footer action runs without a document"
        );
        assert!(
            !states[0].dimmed,
            "New Layer takes only the row dim, not the 30% tier on top"
        );
        assert!(
            states[1..].iter().all(|state| state.dimmed),
            "the stack-gated buttons keep their 30% tier"
        );
    }

    #[test]
    fn footer_buttons_keep_their_pinned_rules_while_a_document_is_open() {
        let open = footer_button_states(FooterButtonInputs {
            active_document: true,
            has_active: true,
            at_bottom: false,
            single: false,
            can_delete: true,
            multi_selected: false,
        });
        assert!(open.iter().all(|state| state.clickable && !state.dimmed));

        let gated = footer_button_states(FooterButtonInputs {
            active_document: true,
            has_active: false,
            at_bottom: true,
            single: true,
            can_delete: false,
            multi_selected: false,
        });
        assert!(gated[0].clickable, "New Layer only needs the document");
        assert!(
            gated[1..]
                .iter()
                .all(|state| !state.clickable && state.dimmed)
        );

        let bottom = footer_button_states(FooterButtonInputs {
            active_document: true,
            has_active: true,
            at_bottom: true,
            single: false,
            can_delete: true,
            multi_selected: false,
        });
        assert!(!bottom[2].clickable, "merge-down refuses the bottom layer");
        assert!(bottom[1].clickable, "duplicate runs on the bottom layer");

        let last = footer_button_states(FooterButtonInputs {
            active_document: true,
            has_active: true,
            at_bottom: false,
            single: true,
            can_delete: false,
            multi_selected: false,
        });
        assert!(
            !last[3].clickable && !last[4].clickable,
            "flatten and delete refuse a one-layer stack"
        );
        assert!(last[1].clickable, "duplicate runs on the only layer");

        let multi_with_deletable = footer_button_states(FooterButtonInputs {
            active_document: true,
            has_active: true,
            at_bottom: true,
            single: false,
            can_delete: true,
            multi_selected: true,
        });
        assert!(
            multi_with_deletable[2].clickable,
            "merge-selected runs on a multi-selection"
        );
        assert!(
            multi_with_deletable[4].clickable,
            "delete follows can_delete_selected_layers"
        );

        let multi_all_selected = footer_button_states(FooterButtonInputs {
            active_document: true,
            has_active: true,
            at_bottom: false,
            single: false,
            can_delete: false,
            multi_selected: true,
        });
        assert!(!multi_all_selected[4].clickable && multi_all_selected[4].dimmed);
    }
}

mod rows;
use rows::layer_list;
pub(crate) use rows::{layer_thumb, layer_thumb_with_badge};
