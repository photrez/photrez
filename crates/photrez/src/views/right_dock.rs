use crate::components::ui;
use crate::display::canvas_bridge::{self, Camera, CanvasImage, NavigatorPreview};
use crate::i18n::t;
use crate::icons;
use crate::state::{AppState, InspectorTab, LayerTab, RightDockLayout};
use crate::tokens::color;
use crate::views::{adjustments_panel, history, layers, properties_panel};

use gpui_kit::base::{h_flex, v_flex};
use gpui_kit::component::Icon;
use gpui_kit::prelude::*;
use gpui_kit::{Bounds, Context, Div, Entity, FontWeight, Pixels, TestSupportExt, div, px};
use std::cell::Cell;
use std::rc::Rc;

const DOCK_W: f32 = 533.0;
/// Stacked layout uses one 272px column, or 300px at the wide breakpoint.
const STACKED_W: f32 = INSPECTOR_W;
const STACKED_W_WIDE: f32 = INSPECTOR_W_WIDE;

/// At viewports of 1536px or wider, the dock widens to 598px with 300px and 298px columns.
const DOCK_W_WIDE: f32 = 598.0;

/// Baseline height is 750px; the workspace sets the runtime height.
#[allow(dead_code)]
const DOCK_H: f32 = 750.0;

const INSPECTOR_W: f32 = 272.0;

const INSPECTOR_W_WIDE: f32 = 300.0;

const LAYER_W: f32 = 260.0;

const LAYER_W_WIDE: f32 = 298.0;

const TAB_BAR_H: f32 = 38.0;

const SPLIT_BORDER: f32 = 1.0;

/// Navigator height is 185px including its 1px top border; the 38px header leaves 146px below.
const NAV_H: f32 = 185.0;
const NAV_HEADER_H: f32 = 38.0;

const UNDERLINE_H: f32 = 2.0;

const TAB_PAD_X: f32 = 12.0;

const TAB_TEXT: f32 = 11.5;

#[allow(clippy::too_many_arguments)] // the dock reads one state record spread across panel inputs
pub fn render(
    state: &Entity<AppState>,
    canvas: Option<&CanvasImage>,
    navigator_preview: Option<&NavigatorPreview>,
    camera: Option<Camera>,
    zoom_percent: Option<u32>,
    wide_layout: bool,
    force_stacked: bool,
    canvas_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    navigator_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    layer_thumbs: &[Option<std::sync::Arc<gpui_kit::RenderImage>>],
    transform_readout: Option<crate::state::LayerTransformReadout>,
    layers_tab_focus: &gpui_kit::FocusHandle,
    history_tab_focus: &gpui_kit::FocusHandle,
    cx: &Context<crate::app::App>,
) -> impl IntoElement {
    let (inspector_tab, layer_tab, stacked) = {
        let s = state.read(cx);
        (
            s.inspector_tab,
            s.layer_tab,
            s.right_dock_layout == RightDockLayout::Stacked || force_stacked,
        )
    };
    let (dock_w, inspector_w, layer_w) = if stacked {
        if wide_layout {
            (STACKED_W_WIDE, STACKED_W_WIDE, STACKED_W_WIDE)
        } else {
            (STACKED_W, STACKED_W, STACKED_W)
        }
    } else if wide_layout {
        (DOCK_W_WIDE, INSPECTOR_W_WIDE, LAYER_W_WIDE)
    } else {
        (DOCK_W, INSPECTOR_W, LAYER_W)
    };
    let document_size = canvas.map(|image| image.dimensions());
    let inspector = inspector_dock(
        inspector_tab,
        state,
        document_size,
        zoom_percent,
        inspector_w,
        transform_readout,
        layer_thumbs,
        stacked,
        cx,
    )
    .id("inspector-dock")
    .test_support();
    let layer = layer_dock(
        layer_tab,
        state,
        canvas,
        navigator_preview,
        camera,
        zoom_percent,
        layer_w,
        canvas_bounds,
        navigator_bounds,
        layer_thumbs,
        layers_tab_focus,
        history_tab_focus,
        stacked,
        cx,
    )
    .id("layer-dock")
    .test_support();
    let dock = if stacked { v_flex() } else { h_flex() };
    dock.id("right-dock")
        .test_support()
        .flex_none()
        .items_stretch()
        .w(px(dock_w))
        .h_full()
        .bg(color::PANEL)
        .child(inspector)
        .child(layer)
}

#[allow(clippy::too_many_arguments)] // the dock reads one state record spread across panel inputs
fn inspector_dock(
    inspector_tab: InspectorTab,
    state: &Entity<AppState>,
    document_size: Option<(u32, u32)>,
    zoom_percent: Option<u32>,
    width: f32,
    transform_readout: Option<crate::state::LayerTransformReadout>,
    layer_thumbs: &[Option<std::sync::Arc<gpui_kit::RenderImage>>],
    stacked: bool,
    cx: &Context<crate::app::App>,
) -> Div {
    let active = inspector_tab_id(&inspector_tab);
    let dock = v_flex()
        .w(px(width))
        .overflow_hidden()
        .bg(color::PANEL)
        .border_color(color::BORDER);
    let dock = if stacked {
        dock.flex_1().min_h(px(0.0)).border_b(px(SPLIT_BORDER))
    } else {
        dock.h_full().flex_none().border_r(px(SPLIT_BORDER))
    };
    dock.child(tab_bar(
        active,
        &["properties", "adjustments"],
        write_inspector_tab,
        state,
        cx,
        None,
    ))
    .child(
        v_flex()
            .id(match inspector_tab {
                InspectorTab::Properties => "inspector-body-properties",
                InspectorTab::Adjustments => "inspector-body-adjustments",
            })
            .test_support()
            .flex_1()
            .min_h(px(0.0))
            .overflow_hidden()
            .child(inspector_body(
                &inspector_tab,
                state,
                document_size,
                zoom_percent,
                transform_readout,
                layer_thumbs,
                cx,
            )),
    )
}

/// Flex wrappers let opaque panel elements fill the inspector body.
fn inspector_body(
    inspector_tab: &InspectorTab,
    state: &Entity<AppState>,
    document_size: Option<(u32, u32)>,
    zoom_percent: Option<u32>,
    transform_readout: Option<crate::state::LayerTransformReadout>,
    layer_thumbs: &[Option<std::sync::Arc<gpui_kit::RenderImage>>],
    cx: &Context<crate::app::App>,
) -> Div {
    match inspector_tab {
        InspectorTab::Adjustments => v_flex()
            .flex_1()
            .min_h(px(0.0))
            .overflow_hidden()
            .child(adjustments_panel::render(state, layer_thumbs, cx)),
        InspectorTab::Properties => {
            v_flex()
                .flex_1()
                .min_h(px(0.0))
                .overflow_hidden()
                .child(properties_panel::render(
                    state,
                    document_size,
                    zoom_percent,
                    transform_readout,
                    layer_thumbs,
                    cx,
                ))
        }
    }
}

#[allow(clippy::too_many_arguments)] // the dock reads one state record spread across panel inputs
fn layer_dock(
    layer_tab: LayerTab,
    state: &Entity<AppState>,
    canvas: Option<&CanvasImage>,
    navigator_preview: Option<&NavigatorPreview>,
    camera: Option<Camera>,
    zoom_percent: Option<u32>,
    width: f32,
    canvas_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    navigator_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    layer_thumbs: &[Option<std::sync::Arc<gpui_kit::RenderImage>>],
    layers_tab_focus: &gpui_kit::FocusHandle,
    history_tab_focus: &gpui_kit::FocusHandle,
    stacked: bool,
    cx: &Context<crate::app::App>,
) -> Div {
    let active = layer_tab_id(&layer_tab);
    let dock = v_flex().w(px(width)).overflow_hidden().bg(color::PANEL);
    let dock = if stacked {
        dock.flex_1().min_h(px(0.0))
    } else {
        dock.h_full().flex_none()
    };
    dock.child(tab_bar(
        active,
        &["layers", "history"],
        write_layer_tab,
        state,
        cx,
        Some(&[layers_tab_focus.clone(), history_tab_focus.clone()]),
    ))
    .child(
        v_flex()
            .id(match layer_tab {
                LayerTab::Layers => "layer-body-layers",
                LayerTab::History => "layer-body-history",
            })
            .test_support()
            .flex_1()
            .min_h(px(0.0))
            .overflow_hidden()
            .child(layer_body(&layer_tab, state, layer_thumbs, cx)),
    )
    .child(
        navigator(
            state,
            canvas,
            navigator_preview,
            camera,
            zoom_percent,
            canvas_bounds,
            navigator_bounds,
            cx,
        )
        .id("navigator")
        .test_support(),
    )
}

/// Flex wrappers let opaque panel elements fill the column and keep the Layers footer at the bottom.
fn layer_body(
    layer_tab: &LayerTab,
    state: &Entity<AppState>,
    layer_thumbs: &[Option<std::sync::Arc<gpui_kit::RenderImage>>],
    cx: &Context<crate::app::App>,
) -> Div {
    match layer_tab {
        LayerTab::History => v_flex()
            .flex_1()
            .min_h(px(0.0))
            .overflow_hidden()
            .child(history::render(state, cx)),
        LayerTab::Layers => v_flex()
            .flex_1()
            .min_h(px(0.0))
            .overflow_hidden()
            .child(layers::render(state, layer_thumbs, cx)),
    }
}

#[allow(clippy::too_many_arguments)] // one section reading one state record plus its canvas inputs
fn zoom_button(
    id: &'static str,
    data: &'static [u8],
    enabled: bool,
    on_click: impl Fn(&mut crate::app::App, &mut Context<crate::app::App>) + 'static,
    cx: &Context<crate::app::App>,
) -> gpui_kit::AnyElement {
    let button = h_flex()
        .id(id)
        .test_support()
        .size(px(20.0))
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .rounded(px(3.0))
        .text_color(color::TEXT_DIM)
        .child(Icon::default().data(data).size(px(12.0)));
    if enabled {
        button
            .hover(|style| style.bg(ui::HOVER_FILL).text_color(color::TEXT))
            .active(|style| style.bg(ui::PRESS_FILL))
            .on_click(
                cx.listener(move |app, _: &gpui_kit::ClickEvent, _window, cx| on_click(app, cx)),
            )
            .into_any_element()
    } else {
        button.into_any_element()
    }
}

/// The Navigator header's collapse toggle, shared by its tab and chevron.
fn collapse_listener(
    state: &Entity<AppState>,
    cx: &Context<crate::app::App>,
) -> impl Fn(&gpui_kit::ClickEvent, &mut gpui_kit::Window, &mut gpui_kit::App) + 'static {
    let state = state.clone();
    cx.listener(move |_app, _: &gpui_kit::ClickEvent, _window, cx| {
        state.update(cx, |s, _| s.navigator_collapsed = !s.navigator_collapsed);
        cx.notify();
    })
}

/// The Navigator collapses to its 38px header; without a document, zoom controls are disabled and dimmed to 50%.
#[allow(clippy::too_many_arguments)] // one section reading one state record plus its canvas inputs
fn navigator(
    state: &Entity<AppState>,
    canvas: Option<&CanvasImage>,
    navigator_preview: Option<&NavigatorPreview>,
    camera: Option<Camera>,
    zoom_percent: Option<u32>,
    canvas_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    navigator_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    cx: &Context<crate::app::App>,
) -> Div {
    let (has_document, collapsed) = {
        let s = state.read(cx);
        (s.has_document, s.navigator_collapsed)
    };
    let mut fit_button = div()
        .id("navigator-fit")
        .test_support()
        .p(px(4.0))
        .rounded(px(3.0))
        .text_color(color::TEXT_DIM)
        .child(Icon::default().data(icons::MAXIMIZE).size(px(14.0)));
    let fit = if has_document {
        fit_button = fit_button
            .hover(|style| style.bg(color::WHITE_5).text_color(color::TEXT))
            .active(|style| style.bg(ui::PRESS_FILL))
            .on_click(cx.listener(|app, _: &gpui_kit::ClickEvent, _window, cx| {
                app.fit_to_screen(cx);
            }));
        crate::views::option_bar::controls::tooltip_right(
            state,
            "navigator-fit",
            t("canvasProps.fitToScreen"),
            None,
            cx,
            fit_button,
        )
        .into_any_element()
    } else {
        fit_button
            .opacity(crate::views::layers::disabled_row_opacity())
            .into_any_element()
    };
    let tab = h_flex()
        .id("navigator-tab")
        .test_support()
        .relative()
        .h_full()
        .items_center()
        .px(px(TAB_PAD_X))
        .text_size(px(TAB_TEXT))
        .font_family(ui::FONT_UI)
        .font_weight(FontWeight(500.))
        .text_color(if collapsed {
            color::TEXT_DIM
        } else {
            color::TEXT
        })
        .hover(|style| style.text_color(color::TEXT))
        .on_click(collapse_listener(state, cx))
        .child(t("panels.navigator"))
        .when(!collapsed, |el| {
            el.child(
                div()
                    .absolute()
                    .bottom(px(0.0))
                    .left(px(0.0))
                    .right(px(0.0))
                    .h(px(UNDERLINE_H))
                    .bg(color::ACCENT),
            )
        });
    let collapse = h_flex()
        .id("navigator-collapse")
        .test_support()
        .h_full()
        .items_center()
        .justify_center()
        .px(px(6.0))
        .rounded(px(3.0))
        .text_color(color::TEXT_DIM)
        .hover(|style| style.bg(ui::HOVER_FILL).text_color(color::TEXT))
        .active(|style| style.bg(ui::PRESS_FILL))
        .on_click(collapse_listener(state, cx))
        .child(
            Icon::default()
                .data(if collapsed {
                    icons::CHEVRON_RIGHT
                } else {
                    icons::CHEVRON_DOWN
                })
                .size(px(14.0)),
        );
    let header = h_flex()
        .w_full()
        .h(px(NAV_HEADER_H))
        .flex_shrink_0()
        .items_center()
        .justify_between()
        .when(!collapsed, |el| {
            el.border_b(px(SPLIT_BORDER)).border_color(color::BORDER)
        })
        .child(tab)
        .child(
            h_flex()
                .items_center()
                .gap(px(6.0))
                .pr(px(12.0))
                .when(!collapsed, |el| el.child(fit))
                .child(collapse),
        );
    if collapsed {
        return v_flex()
            .w_full()
            .flex_shrink_0()
            .border_t(px(SPLIT_BORDER))
            .border_color(color::BORDER)
            .bg(color::PANEL)
            .child(header);
    }
    let preview = v_flex()
        .relative()
        .w_full()
        .flex_1()
        .min_h(px(0.0))
        .overflow_hidden();
    let preview = if canvas.is_some() {
        let preview_element = canvas_bridge::navigator_element(
            canvas,
            navigator_preview,
            camera,
            canvas_bounds,
            Rc::clone(&navigator_bounds),
        );
        let nav_pan_capture = state.read(cx).bounds.nav_pan_capture.clone();
        preview
            .child(preview_element)
            .child(zoom_track::PointerCaptureSurface::new(
                div()
                    .id("navigator-hitbox")
                    .test_support()
                    .absolute()
                    .inset(px(0.0)),
                cx.entity().downgrade(),
                nav_pan_capture,
                zoom_track::DragTarget::NavigatorPan,
            ))
    } else {
        preview.child(
            div()
                .id("navigator-empty")
                .test_support()
                .absolute()
                .inset(px(8.0))
                .border_1()
                .border_dashed()
                .border_color(color::BORDER)
                .rounded(px(3.0))
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(8.0))
                .child(
                    Icon::default()
                        .data(icons::IMAGE)
                        .size(px(20.0))
                        .text_color(color::TEXT_DIM)
                        .opacity(0.5),
                )
                .child(
                    div()
                        .text_size(px(12.0))
                        .font_family(ui::FONT_UI)
                        .text_color(color::TEXT_DIM)
                        .child(t("history.noImageOpen")),
                ),
        )
    };
    let fraction = zoom_fraction(zoom_percent);
    let zoom_label = zoom_percent
        .map(|percent| format!("{percent}%"))
        .unwrap_or_else(|| "100%".to_string());
    let (zoom_bounds, zoom_capture, zoom_focus) = {
        let s = state.read(cx);
        (
            s.bounds.nav_zoom_track.clone(),
            s.bounds.nav_zoom_capture.clone(),
            s.slider_focus_for(crate::state::SliderTarget::NavigatorZoom),
        )
    };
    let track_visual = h_flex()
        .id("navigator-zoom-track")
        .test_support()
        .relative()
        .flex_1()
        .h(px(14.0))
        .items_center()
        .child(ui::slider(
            fraction * 100.0,
            None,
            ui::SliderKind::Default,
            true,
        ));
    let track = if has_document {
        let app = cx.entity().downgrade();
        let aria_zoom = zoom_percent
            .map(f64::from)
            .unwrap_or(100.0)
            .clamp(5.0, 400.0);
        let track_visual = track_visual
            .role(gpui_kit::Role::Slider)
            .aria_label(t("status.zoom"))
            .aria_numeric_value(aria_zoom)
            .aria_numeric_value_step(1.0)
            .aria_min_numeric_value(5.0)
            .aria_max_numeric_value(400.0)
            .on_a11y_action(gpui_kit::AccessibleAction::Increment, {
                let app = app.clone();
                move |_, _, cx| {
                    if let Some(app) = app.upgrade() {
                        app.update(cx, |app, cx| app.step_navigator_zoom(1.0, cx));
                    }
                }
            })
            .on_a11y_action(gpui_kit::AccessibleAction::Decrement, {
                let app = app.clone();
                move |_, _, cx| {
                    if let Some(app) = app.upgrade() {
                        app.update(cx, |app, cx| app.step_navigator_zoom(-1.0, cx));
                    }
                }
            });
        let track_visual = crate::views::option_bar::slider_surface::track_focus_and_keys(
            track_visual,
            &zoom_focus,
            crate::state::SliderTarget::NavigatorZoom,
            cx,
        );
        zoom_track::PointerCaptureSurface::new(
            track_visual,
            app,
            zoom_capture,
            zoom_track::DragTarget::ZoomTrack {
                bounds: zoom_bounds,
                focus: zoom_focus,
            },
        )
        .into_any_element()
    } else {
        track_visual.into_any_element()
    };
    let minus = zoom_button(
        "navigator-zoom-out",
        icons::MINUS,
        has_document,
        |app, cx| app.zoom_out(cx),
        cx,
    );
    let plus = zoom_button(
        "navigator-zoom-in",
        icons::PLUS,
        has_document,
        |app, cx| app.zoom_in(cx),
        cx,
    );
    v_flex()
        .w_full()
        .h(px(NAV_H))
        .flex_shrink_0()
        .border_t(px(SPLIT_BORDER))
        .border_color(color::BORDER)
        .bg(color::PANEL)
        .child(header)
        .child(preview)
        .child(
            h_flex()
                .id("navigator-zoom-row")
                .test_support()
                .w_full()
                .flex_shrink_0()
                .items_center()
                .gap(px(10.0))
                .px(px(12.0))
                .py(px(8.0))
                .when(!has_document, |el| {
                    el.opacity(crate::views::layers::disabled_row_opacity())
                })
                .child(minus)
                .child(track)
                .child(plus)
                .child(
                    div()
                        .id("navigator-zoom-value")
                        .test_support()
                        .text_size(px(11.5))
                        .font_family(ui::FONT_UI)
                        .text_color(color::TEXT)
                        .child(zoom_label),
                ),
        )
}

fn zoom_fraction(zoom_percent: Option<u32>) -> f32 {
    zoom_percent
        .map(|percent| {
            (percent as f32 / 100. - crate::app::NAV_ZOOM_MIN)
                / (crate::app::NAV_ZOOM_MAX - crate::app::NAV_ZOOM_MIN)
        })
        .unwrap_or(0.0)
        .clamp(0.0, 1.0)
}

mod tabs;
#[cfg(test)]
mod tests;
mod zoom_track;

#[cfg(test)]
use tabs::{inspector_tab_from_id, layer_tab_from_id};
use tabs::{inspector_tab_id, layer_tab_id, tab_bar, write_inspector_tab, write_layer_tab};
