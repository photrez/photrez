//! The Properties (inspector) panel: 272px wide in the InspectorDock slot.
//! Every scrollable area reserves a 6px scrollbar gutter. The thumbnail is
//! canvas-drawn, so its pixels are not reproducible from a static view.

use crate::components::ui;
use crate::i18n::t;
use crate::icons;
use crate::tokens::color;

use gpui_kit::base::{h_flex, v_flex};
use gpui_kit::component::Icon;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::prelude::*;
use gpui_kit::{Div, FontWeight, TestSupportExt, div, px, relative};

/// The inspector dock's width at the wide breakpoint: 272 px. The parent dock
/// sets size, so this documents the baseline rather than driving layout.
#[expect(
    dead_code,
    reason = "documents baseline geometry; parent dock sets size via w_full()/h_full()"
)]
const PANEL_W: f32 = 272.0;

/// Content height below the 38px tab bar: 750 - 38.
#[expect(
    dead_code,
    reason = "documents baseline geometry; flex_1 column grows instead of pinning"
)]
const PANEL_H: f32 = 712.0;

/// The panel's horizontal inset: 12px, the first ink pixel in `dock-properties.png`.
const PAD_X: f32 = 14.0;

/// 10px — the inset around each section's content.
const PAD_Y: f32 = 10.0;

/// 10px between the thumbnail and its text.
const THUMB_GAP: f32 = 10.0;

/// 8px between a `SectionHeader` and the block under it.
const HEADER_GAP: f32 = 8.0;

/// 8px inside the "Selected Layer" box.
const BOX_PAD: f32 = 8.0;

/// The layer thumbnail's canvas is 34x34.
const THUMB: f32 = 34.0;

/// 6px — the slot's internal gap.
const SLOT_GAP: f32 = 6.0;

/// 26px — the Actions and Quick rows' buttons.
const BTN: f32 = 26.0;

/// 4px / 3px corner radii.
const R4: f32 = 4.0;
const R3: f32 = 3.0;

/// 16px / 15px — a section header's icon box and icon.
const HDR_ICON_BOX: f32 = 16.0;
const HDR_ICON: f32 = 15.0;

/// 12.5px, medium weight — `SectionHeader`'s label.
const HDR_TEXT: f32 = 12.5;

/// The card's live subtitle, pinned by a test in this module's `tests`.
pub(crate) fn selected_layer_subtitle(kind: &str, width: u32, height: u32) -> String {
    format!("{kind} layer \u{b7} {width} \u{d7} {height} px")
}

/// The wired Actions row: (test id, handler) in [ACTIONS] table order.
type ActionHandler = fn(&mut crate::app::App, &mut Context<crate::app::App>) -> Result<(), String>;
const ACTION_HANDLERS: &[(&str, ActionHandler)] = &[
    ("prop-flip-h", |app, cx| app.flip_selected_layer(true, cx)),
    ("prop-flip-v", |app, cx| app.flip_selected_layer(false, cx)),
    ("prop-reset", |app, cx| app.reset_selected_transform(cx)),
];

// Action button labels are catalog keys; rendered at the call site via `t()`.
pub const ACTIONS: &[(&[u8], &str)] = &[
    (icons::FLIP_H, "properties.flipH"),
    (icons::FLIP_V, "properties.flipV"),
    (icons::ROTATE_CCW, "common.reset"),
];

// The wired Quick row: (test id, icon, tooltip key) in display order:
// center horizontally, center vertically, fit to canvas, rotate 90\u{b0} CCW,
// rotate 90\u{b0} CW. Each tooltip key names the same action as its button.
pub const QUICK_ACTIONS: &[(&str, &[u8], &str)] = &[
    ("prop-quick-center-h", icons::ALIGN_H, "properties.centerH"),
    ("prop-quick-center-v", icons::ALIGN_V, "properties.centerV"),
    (
        "prop-quick-fit-canvas",
        icons::MAXIMIZE,
        "properties.fitCanvas",
    ),
    (
        "prop-quick-rotate-ccw",
        icons::ROTATE_CCW,
        "properties.rotateCCW",
    ),
    (
        "prop-quick-rotate-cw",
        icons::ROTATE_CW,
        "properties.rotateCW",
    ),
];

pub fn render(
    state: &gpui_kit::Entity<crate::state::AppState>,
    document_size: Option<(u32, u32)>,
    zoom_percent: Option<u32>,
    transform_readout: Option<crate::state::LayerTransformReadout>,
    layer_thumbs: &[Option<std::sync::Arc<gpui_kit::RenderImage>>],
    cx: &Context<crate::app::App>,
) -> impl IntoElement {
    let (has_document, has_layers, multi, no_selection) = {
        let s = state.read(cx);
        (
            s.has_document,
            !s.layers.is_empty(),
            s.selected_layers.len() > 1,
            s.selected_layers.is_empty(),
        )
    };
    let body = if !has_document {
        v_flex()
            .flex_1()
            .min_h(px(0.0))
            .child(no_image_open("properties-no-image"))
    } else if !has_layers || no_selection {
        v_flex().child(canvas_properties(state, document_size, zoom_percent, cx))
    } else if multi {
        v_flex().child(multi_layers_section(state, cx))
    } else {
        let text_selected = state.read(cx).selected_layer_type.as_deref() == Some("text");
        v_flex()
            .child(selected_layer_section(state, layer_thumbs, cx))
            .when(text_selected, |el| el.child(typography_section(state, cx)))
            .child(transform::section(state, transform_readout, cx))
    };
    v_flex()
        .w_full()
        .h_full()
        .overflow_hidden()
        .bg(color::PANEL)
        // Every scrollable area reserves a 6px trailing gutter, even with
        // nothing to scroll; the measured box (x 12..259) wins over the design's
        // prose.
        .child(
            v_flex()
                .id("properties-scroll")
                .test_support()
                .flex_1()
                .min_h(px(0.0))
                .overflow_y_scrollbar()
                .child(body),
        )
}

/// The no-document branch both inspector panels mount: icon + two centred
/// lines. `id` gives each panel its own test id.
pub(crate) fn no_image_open(id: &'static str) -> impl IntoElement {
    v_flex()
        .id(id)
        .test_support()
        .flex_1()
        .h_full()
        .items_center()
        .justify_center()
        .gap(px(12.0))
        .px(px(24.0))
        .text_center()
        .child(
            Icon::default()
                .data(icons::SLIDERS)
                .size(px(24.0))
                .text_color(color::TEXT_DIM),
        )
        .child(
            div()
                .text_size(px(13.0))
                .font_family(ui::FONT_UI)
                .font_weight(FontWeight(500.))
                .text_color(color::TEXT)
                .child(t("properties.noImageOpen")),
        )
        .child(
            div()
                .text_size(px(12.0))
                .font_family(ui::FONT_UI)
                .text_color(color::TEXT_DIM)
                .child(t("properties.noImageOpenDesc")),
        )
}

/// The `CanvasProperties` fallback: document card, canvas facts and actions.
fn canvas_properties(
    state: &gpui_kit::Entity<crate::state::AppState>,
    document_size: Option<(u32, u32)>,
    zoom_percent: Option<u32>,
    cx: &Context<crate::app::App>,
) -> impl IntoElement {
    let (doc_name, width, height, zoom) = {
        let s = state.read(cx);
        let (w, h) = document_size.unwrap_or((0, 0));
        (s.document_name.clone(), w, h, zoom_percent.unwrap_or(100))
    };
    v_flex()
        .w_full()
        .flex_shrink_0()
        .child(
            section_block()
                .child(section_header(
                    icons::IMAGE,
                    &t("canvasProps.selectedDocument"),
                ))
                .child(
                    h_flex()
                        .mt(px(12.0))
                        .items_center()
                        .gap(px(12.0))
                        .rounded(px(R4))
                        .border(px(1.0))
                        .border_color(color::DIVIDER)
                        .bg(color::FIELD)
                        .p(px(10.0))
                        .child(
                            div()
                                .w(px(THUMB))
                                .h(px(THUMB))
                                .flex()
                                .items_center()
                                .justify_center()
                                .flex_shrink_0()
                                .rounded(px(R3))
                                .border(px(1.0))
                                .border_color(color::BORDER)
                                .child(
                                    Icon::default()
                                        .data(icons::IMAGE)
                                        .size(px(20.0))
                                        .text_color(color::TEXT_DIM),
                                ),
                        )
                        .child(
                            v_flex()
                                .min_w(px(0.0))
                                .flex_1()
                                .child(
                                    div()
                                        .overflow_hidden()
                                        .text_size(px(12.5))
                                        .font_family(ui::FONT_UI)
                                        .font_weight(FontWeight(500.))
                                        .text_color(color::TEXT)
                                        .child(doc_name),
                                )
                                .child(
                                    div()
                                        .mt(px(2.0))
                                        .text_size(px(11.0))
                                        .font_family(ui::FONT_UI)
                                        .text_color(color::TEXT_DIM)
                                        .child(format!(
                                            "{} \u{b7} {width} \u{d7} {height} px",
                                            t("status.canvas")
                                        )),
                                ),
                        ),
                ),
        )
        .child(
            section_block()
                .child(section_header(icons::IMAGE, &t("status.canvas")))
                .child(
                    v_flex()
                        .mt(px(12.0))
                        .gap(px(8.0))
                        .w_full()
                        .child(ui::prop_row(
                            &t("tools.options.size"),
                            canvas_property_button(
                                "canvas-size",
                                &format!("{width} \u{d7} {height} px"),
                                icons::CROP,
                                cx,
                                |app, window, cx| app.begin_resize_canvas(window, cx),
                            ),
                        ))
                        .child(ui::prop_row(
                            &t("canvasProps.mode"),
                            ui::num_field(None, None, "RGB / 8", None),
                        ))
                        .child(ui::prop_row(
                            &t("canvasProps.profile"),
                            ui::num_field(None, None, "sRGB IEC61966-2.1", None),
                        ))
                        .child(ui::prop_row(
                            &t("status.zoom"),
                            canvas_property_button(
                                "canvas-fit",
                                &format!("{zoom} %"),
                                icons::MAXIMIZE,
                                cx,
                                |app, _window, cx| {
                                    app.fit_to_screen(cx);
                                    Ok(())
                                },
                            ),
                        )),
                ),
        )
        .child(
            section_block()
                .child(section_header(
                    icons::MAXIMIZE,
                    &t("canvasProps.quickActions"),
                ))
                .child(
                    v_flex()
                        .mt(px(12.0))
                        .gap(px(8.0))
                        .w_full()
                        .child(canvas_action_button(
                            "canvas-action-fit",
                            icons::MAXIMIZE,
                            &t("canvasProps.fitToScreen"),
                            ActionTone::Field,
                            cx,
                            |app, _window, cx| {
                                app.fit_to_screen(cx);
                                Ok(())
                            },
                        ))
                        .child(canvas_action_button(
                            "canvas-action-resize",
                            icons::CROP,
                            &t("menus.items.resizeCanvas"),
                            ActionTone::Field,
                            cx,
                            |app, window, cx| app.begin_resize_canvas(window, cx),
                        )),
                ),
        )
}

pub(super) fn section_block() -> Div {
    v_flex()
        .w_full()
        .flex_shrink_0()
        .px(px(PAD_X))
        .py(px(PAD_Y))
        .border_b(px(1.0))
        .border_color(color::DIVIDER)
}

fn canvas_property_button(
    id: &'static str,
    value: &str,
    icon: &'static [u8],
    cx: &Context<crate::app::App>,
    action: impl Fn(
        &mut crate::app::App,
        &mut gpui_kit::Window,
        &mut Context<crate::app::App>,
    ) -> Result<(), String>
    + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .test_support()
        .flex_1()
        .min_w(px(0.0))
        .h(px(BTN))
        .flex()
        .items_center()
        .justify_between()
        .rounded(px(R4))
        .border(px(1.0))
        .border_color(color::FIELD_BORDER)
        .bg(color::FIELD)
        .px(px(10.0))
        .text_size(px(12.0))
        .font_family(ui::FONT_UI)
        .text_color(color::TEXT)
        .hover(|s| s.bg(color::WHITE_45).border_color(color::TEXT_DIM))
        .on_click(
            cx.listener(move |app, _: &gpui_kit::ClickEvent, window, cx| {
                let result = action(app, window, cx);
                match result {
                    Ok(()) => app.set_status_error(None, cx),
                    Err(error) => app.set_status_error(Some(format!("Canvas: {error}")), cx),
                }
            }),
        )
        .child(value.to_string())
        .child(
            Icon::default()
                .data(icon)
                .size(px(14.0))
                .text_color(color::TEXT_DIM),
        )
}

/// The two tones a canvas action row comes in. Each carries the resting fill,
/// the hovered fill and the label and icon colours the design pairs with them,
/// so the hover state is a property of the row rather than of one caller.
#[derive(Clone, Copy)]
pub(crate) enum ActionTone {
    Field,
    Destructive,
}

impl ActionTone {
    /// A function rather than inline styling so the four tiers are assertable
    /// without a window.
    pub(crate) fn colours(
        self,
    ) -> (
        gpui_kit::Hsla,
        gpui_kit::Hsla,
        gpui_kit::Hsla,
        gpui_kit::Hsla,
    ) {
        match self {
            Self::Field => (
                color::FIELD,
                color::FIELD_BORDER,
                color::TEXT,
                color::TEXT_DIM,
            ),
            Self::Destructive => (
                color::DESTRUCTIVE.opacity(0.1),
                color::DESTRUCTIVE.opacity(0.2),
                color::RED_400,
                color::RED_400,
            ),
        }
    }
}

pub(super) fn canvas_action_button(
    id: &'static str,
    icon: &'static [u8],
    label: &str,
    tone: ActionTone,
    cx: &Context<crate::app::App>,
    action: impl Fn(
        &mut crate::app::App,
        &mut gpui_kit::Window,
        &mut Context<crate::app::App>,
    ) -> Result<(), String>
    + 'static,
) -> impl IntoElement {
    let (fill, hover, text, icon_text) = tone.colours();
    h_flex()
        .id(id)
        .test_support()
        .w_full()
        .h(px(30.0))
        .items_center()
        .gap(px(8.0))
        .rounded(px(R4))
        .border(px(1.0))
        .border_color(color::FIELD_BORDER)
        .bg(fill)
        .hover(|style| style.bg(hover))
        .px(px(10.0))
        .text_size(px(12.0))
        .font_family(ui::FONT_UI)
        .text_color(text)
        .on_click(
            cx.listener(move |app, _: &gpui_kit::ClickEvent, window, cx| {
                let result = action(app, window, cx);
                match result {
                    Ok(()) => app.set_status_error(None, cx),
                    Err(error) => app.set_status_error(Some(format!("Canvas: {error}")), cx),
                }
            }),
        )
        .child(
            Icon::default()
                .data(icon)
                .size(px(14.0))
                .text_color(icon_text),
        )
        .child(label.to_string())
}

/// A section header: a 16px icon box with a 15px icon, an 8px gap, then a
/// 12.5px medium label. `trailing` is omitted: no captured panel uses it.
pub(super) fn section_header(icon: &'static [u8], label: &str) -> Div {
    h_flex().items_center().justify_between().child(
        h_flex()
            .items_center()
            .gap(px(8.0))
            .child(
                div()
                    .w(px(HDR_ICON_BOX))
                    .h(px(HDR_ICON_BOX))
                    .flex()
                    .items_center()
                    .justify_center()
                    .flex_shrink_0()
                    .child(
                        Icon::default()
                            .data(icon)
                            .size(px(HDR_ICON))
                            .text_color(color::TEXT_DIM),
                    ),
            )
            .child(
                div()
                    .text_size(px(HDR_TEXT))
                    .font_family(ui::FONT_UI)
                    .font_weight(FontWeight(500.))
                    .text_color(color::TEXT)
                    .child(label.to_string()),
            ),
    )
}

/// The "Selected Layer" section: header, then the bordered thumb+text box,
/// fed from the app's live selection projection.
fn selected_layer_section(
    state: &gpui_kit::Entity<crate::state::AppState>,
    layer_thumbs: &[Option<std::sync::Arc<gpui_kit::RenderImage>>],
    cx: &Context<crate::app::App>,
) -> Div {
    let (name, type_label, width, height, thumb, is_text) = {
        let s = state.read(cx);
        let index = s
            .layers
            .iter()
            .position(|row| row.id == s.selected_layer)
            .unwrap_or(0);
        let type_label = match s.selected_layer_type.as_deref() {
            Some("shape") => "Shape",
            Some("text") => "Text",
            _ => "Image",
        };
        (
            s.active_layer_name.clone(),
            type_label,
            s.active_layer_width,
            s.active_layer_height,
            layer_thumbs.get(index).and_then(|thumb| thumb.as_ref()),
            s.selected_layer_type.as_deref() == Some("text"),
        )
    };
    v_flex()
        .w_full()
        .flex_shrink_0()
        .px(px(PAD_X))
        .py(px(PAD_Y))
        .border_b(px(1.0))
        .border_color(color::DIVIDER)
        .child(section_header(
            icons::LAYERS,
            &t("properties.selectedLayer"),
        ))
        .child(
            div()
                .mt(px(HEADER_GAP))
                .flex()
                .items_center()
                .gap(px(THUMB_GAP))
                .rounded(px(R4))
                .border(px(1.0))
                .border_color(color::DIVIDER)
                .bg(color::FIELD)
                .p(px(BOX_PAD))
                .child(crate::views::layers::layer_thumb_with_badge(
                    thumb,
                    is_text,
                    "properties-text-badge",
                ))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w(px(0.0))
                        .gap(px(2.0))
                        .child(
                            div()
                                .text_size(px(11.5))
                                .font_family(ui::FONT_UI)
                                .font_weight(FontWeight(500.))
                                .line_height(relative(1.1))
                                .text_color(color::TEXT)
                                .child(name),
                        )
                        .child(
                            div()
                                .text_size(px(10.5))
                                .font_family(ui::FONT_UI)
                                .line_height(relative(1.15))
                                .text_color(color::TEXT_DIM)
                                .child(selected_layer_subtitle(type_label, width, height)),
                        ),
                ),
        )
}

/// One labelled row: 50px caption, then the slot beside it.
/// The status hint: the dim lock hint above
/// the transform rows.
fn status_hint(id: &'static str, message: String) -> impl IntoElement {
    h_flex()
        .id(id)
        .test_support()
        .w_full()
        .mt(px(HEADER_GAP))
        .items_start()
        .gap(px(8.0))
        .rounded(px(4.0))
        .border_1()
        .border_color(color::DIVIDER)
        .bg(color::FIELD)
        .px(px(10.0))
        .py(px(8.0))
        .child(
            div().mt(px(2.0)).flex_shrink_0().child(
                Icon::default()
                    .data(icons::SLIDERS)
                    .size(px(14.0))
                    .text_color(color::TEXT_DIM),
            ),
        )
        .child(
            div()
                .text_size(px(11.0))
                .line_height(px(15.0))
                .text_color(color::TEXT_DIM)
                .child(message),
        )
}

fn panel_button_shell(id: &'static str) -> gpui_kit::Stateful<Div> {
    div()
        .id(id)
        .flex_1()
        .min_w(px(0.0))
        .overflow_hidden()
        .h(px(BTN))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(R4))
        .border(px(1.0))
        .border_color(color::FIELD_BORDER)
        .bg(color::FIELD)
}

fn report_action(
    app: &mut crate::app::App,
    label: &str,
    result: Result<(), String>,
    cx: &mut Context<crate::app::App>,
) {
    match result {
        Ok(()) => app.set_status_error(None, cx),
        Err(error) => app.set_status_error(Some(format!("{label}: {error}")), cx),
    }
}

/// The Actions-row button: the captured chrome with the wired handler and the
/// test id the mounted tests click (`prop-flip-h` etc.).
fn wired_action_button(
    icon: &'static [u8],
    id: &'static str,
    label: String,
    enabled: bool,
    cx: &Context<crate::app::App>,
    action: ActionHandler,
) -> impl IntoElement {
    let mut button = panel_button_shell(id)
        .test_support()
        .gap(px(4.0))
        .px(px(6.0))
        .child(
            Icon::default()
                .data(icon)
                .size(px(12.0))
                .text_color(color::TEXT),
        )
        .child(
            // min_w(0) keeps the label shrinkable if it ever outgrows the slot;
            // at the current chrome it fits on one line.
            div()
                .min_w(px(0.0))
                .text_size(px(10.5))
                .font_family(ui::FONT_UI)
                .text_color(color::TEXT)
                .child(label.to_string()),
        );
    if enabled {
        button = button
            .hover(|s| s.bg(ui::HOVER_FILL))
            .active(|s| s.bg(ui::PRESS_FILL))
            .on_click(
                cx.listener(move |app, _: &gpui_kit::ClickEvent, _window, cx| {
                    let result = action(app, cx);
                    report_action(app, "Properties", result, cx);
                }),
            );
    } else {
        button = button.opacity(0.35);
    }
    button
}

/// The Quick-row button: a 14px glyph, icon only. Hover publishes the tooltip
/// key through the shared live-tooltip state; disabled dims it and drops the
/// click handler.
#[allow(clippy::too_many_arguments)]
fn quick_action_button(
    state: &gpui_kit::Entity<crate::state::AppState>,
    id: &'static str,
    icon: &'static [u8],
    tooltip: String,
    enabled: bool,
    cx: &Context<crate::app::App>,
    action: ActionHandler,
) -> impl IntoElement {
    let shown = {
        let s = state.read(cx);
        s.tooltip.as_deref() == Some(id) && crate::views::tooltips::tooltip_ready(s, cx)
    };
    let hover_id = id.to_string();
    let mut button = panel_button_shell(id)
        .test_support()
        .px(px(8.0))
        .aria_label(tooltip.clone())
        .on_mouse_down(
            gpui_kit::MouseButton::Left,
            cx.listener(|app, _, _, cx| app.dismiss_tooltip_on_click(cx)),
        )
        .on_hover(cx.listener(move |app, hovered: &bool, _window, cx| {
            if *hovered {
                app.set_tooltip(Some(hover_id.clone()), cx);
            } else {
                app.clear_tooltip(&hover_id, cx);
            }
        }))
        .child(
            Icon::default()
                .data(icon)
                .size(px(14.0))
                .text_color(color::TEXT_DIM),
        );
    if enabled {
        button = button
            .hover(|s| s.bg(ui::HOVER_FILL))
            .active(|s| s.bg(ui::PRESS_FILL))
            .on_click(
                cx.listener(move |app, _: &gpui_kit::ClickEvent, _window, cx| {
                    let result = action(app, cx);
                    report_action(app, "Properties", result, cx);
                }),
            );
    } else {
        button = button.opacity(0.35);
    }
    let tip = tooltip;
    let mut wrapper = h_flex()
        .id(format!("{id}-hover"))
        .relative()
        .flex_1()
        .min_w(px(0.0))
        .items_center()
        .child(button);
    if shown {
        wrapper = wrapper.child(gpui_kit::deferred(
            crate::views::tooltips::tooltip(&tip, None)
                .id(format!("{id}-tooltip"))
                .test_support()
                .absolute()
                .bottom(px(BTN + 6.0))
                .right(px(0.0)),
        ));
    }
    wrapper
}

use multi_layer::*;
use typography::*;

mod multi_layer;
mod transform;
mod typography;

#[cfg(test)]
mod tests;
