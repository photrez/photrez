//! Screen-level composition of the native shell.
//!
//! The editor shell: title bar, menu bar, tool rail, option bar, canvas,
//! right dock and status bar. Every nested region is a function call so
//! each can be `cargo check`ed in isolation.

use crate::display::canvas_bridge::{self, Camera, CanvasImage, CheckerCache};
use crate::state::AppState;
use crate::tokens::color;
use crate::views::{
    brush_menu, color_picker, dialogs, document_tabs, empty_state, loading, menus, option_bar,
    right_dock, status_bar, title_bar, toasts, tool_rail, tooltips,
};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gpui_kit::base::{h_flex, v_flex};
#[cfg(feature = "agent-bridge")]
use gpui_kit::component::button::Button;
use gpui_kit::prelude::*;
use gpui_kit::{AnimationExt, Bounds, Context, Entity, Pixels, TestSupportExt, Window, div, px};

/// Title bar height: 46px.
const TITLEBAR_H: f32 = 46.0;
/// Status bar height: 24px.
const STATUSBAR_H: f32 = 24.0;
/// Tool rail width: 52px.
const RAIL_W: f32 = 52.0;
/// Right dock width: 533px.
const DOCK_W: f32 = 533.0;
/// Right dock width at the wide breakpoint: 272+1+260 widens to 300+298.
const DOCK_W_WIDE: f32 = 598.0;
/// The dock stacks below this breakpoint (the 0.1 build's `lg`): one 272px
/// column, the inspector above the layer dock, like the stacked layout.
const NARROW_LAYOUT_W: f32 = 1024.0;
/// The stacked dock's width: one 272px column.
const STACKED_W: f32 = 272.0;
/// The stacked dock at the wide breakpoint: 300px.
const STACKED_W_WIDE: f32 = 300.0;
/// Document tabs height: 38px.
const TABBAR_H: f32 = 38.0;
/// Option bar height: 38px.
const OPTIONBAR_H: f32 = 38.0;
/// Text overlay hint strip width (the captured badge is 270 physical px).
const HINT_W: f32 = 216.0;
/// What the edit box's ring adds on each side: a 1px and a 2px band. The
/// overlay origin and the hint strip's offsets give it back.
const RING: f32 = 3.0;

/// Renewal control for a grant that passed its deadline. Reopening the dialog
/// hands the choice to the existing allow-read and allow-write buttons; only
/// that explicit choice resets the deadline.
#[cfg(feature = "agent-bridge")]
fn bridge_expired_bar(cx: &mut Context<crate::app::App>) -> impl IntoElement {
    div()
        .id("bridge-expired-bar")
        .occlude()
        .test_support()
        .absolute()
        .bottom(px(16.0))
        .left(px(16.0))
        .px(px(12.0))
        .py(px(8.0))
        .rounded(px(6.0))
        .border_1()
        .border_color(crate::components::ui::DIALOG_BORDER)
        .bg(color::PANEL)
        .shadow(crate::components::ui::shadow_popover())
        .child(
            h_flex()
                .items_center()
                .gap(px(12.0))
                .child(
                    div()
                        .font_family(crate::components::ui::FONT_UI)
                        .text_size(px(12.0))
                        .text_color(color::TEXT)
                        .child(rust_i18n::t!("dialogs.agentConsent.expired")),
                )
                .child(
                    Button::new("bridge-renew")
                        .label(rust_i18n::t!("dialogs.agentConsent.renewAccess"))
                        .h(px(26.0))
                        .px(px(10.0))
                        .rounded(px(4.0))
                        .border_1()
                        .border_color(color::ACCENT)
                        .bg(color::ACCENT)
                        .text_color(color::BG)
                        .on_click(cx.listener(|app, _: &gpui_kit::ClickEvent, _window, cx| {
                            cx.stop_propagation();
                            app.state.update(cx, |state, cx| {
                                state.open_dialog(crate::state::DialogId::AgentConsent);
                                cx.notify();
                            });
                        })),
                ),
        )
}

#[cfg(not(feature = "agent-bridge"))]
fn bridge_expired_bar(_cx: &mut Context<crate::app::App>) -> impl IntoElement {
    div()
}
/// Render the full shell for one frame.
///
/// Geometry of the shell regions:
///
/// ```text
/// <photrez-app>           BG (#171717)
///   AppTitleBar          (46px)
///   <main> flex_1 min_h_0
///     LeftToolRail        52px
///     <center col> flex_1 min_w_0
///       DocumentTabs      (38px)
///       OptionBar         (38px)
///       Canvas            flex_1  <- 668px at 820px window
///     RightDock           533px (only when dock_open)
///   BottomStatusBar        (24px)
/// ```
///
/// `state` is the live state entity, not a snapshot: the tool rail and the
/// dock's tab bars write their selection back into it, and every field the
/// shell reads here is `Copy`, so one read per frame is enough.
#[allow(clippy::too_many_arguments)] // the shell composes one frame from the whole app state
pub(crate) fn render(
    state: &Entity<AppState>,
    window: &mut Window,
    canvas: Option<&CanvasImage>,
    navigator_preview: Option<&canvas_bridge::NavigatorPreview>,
    gpu_present: Option<crate::display::gpu_viewport::GpuPresent>,
    camera: Option<Camera>,
    overlay: canvas_bridge::CanvasOverlay,
    text_transform: Option<photrez_core::document::content::Transform2D>,
    canvas_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    checker: Rc<RefCell<CheckerCache>>,
    navigator_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    layer_thumbs: &[Option<std::sync::Arc<gpui_kit::RenderImage>>],
    focus_handle: &gpui_kit::FocusHandle,
    layers_tab_focus: &gpui_kit::FocusHandle,
    history_tab_focus: &gpui_kit::FocusHandle,
    resize_focus: &gpui_kit::FocusHandle,
    new_document_focus: &gpui_kit::FocusHandle,
    dialog_focus: &gpui_kit::FocusHandle,
    picker_focus: &gpui_kit::FocusHandle,
    capture: Rc<Cell<Option<gpui_kit::HitboxId>>>,
    color_picker_capture: Rc<Cell<Option<(crate::state::PickerArea, gpui_kit::HitboxId)>>>,
    cursor: crate::input_policy::CursorPolicy,
    has_pixel_selection: bool,
    has_copyable_selection: bool,
    has_selection_clipboard: bool,
    can_undo: bool,
    can_redo: bool,
    committed_selection: Option<photrez_core::document::content::SelectionState>,
    transform_readout: Option<crate::state::LayerTransformReadout>,
    frame: status_bar::FrameMetrics,
    status_tip: String,
    bridge_granted: bool,
    bridge_expired: bool,
    cx: &mut Context<crate::app::App>,
) -> impl IntoElement {
    // One read of the live state; every field the shell branches on is `Copy`.
    let (
        dock_open,
        has_document,
        chrome_visible,
        status_error,
        tabs,
        active_tab,
        selection_flyout_open,
        selection_shape,
        open_menu,
        context_menu,
        layer_context_menu,
        brush_menu,
        active_dialog,
        loading,
        color_picker_open,
        autosave_status,
        text_edit,
        text_editing,
        hud,
        gradient_badge,
    ) = {
        let s = state.read(cx);
        (
            s.dock_open,
            s.has_document,
            s.chrome_visible,
            s.status_error.clone(),
            s.tabs.clone(),
            s.active_tab.clone(),
            s.selection_flyout_open,
            s.selection_shape,
            s.open_menu,
            s.context_menu,
            s.layer_context_menu.clone(),
            s.brush_menu,
            s.active_dialog,
            s.loading,
            s.color_picker.is_some(),
            s.autosave_status,
            s.text_edit.clone(),
            s.text_edit.is_some()
                || s.open_select
                    .is_some_and(crate::app::font_picker::is_font_picker),
            s.hud,
            s.gradient_badge,
        )
    };
    // The shell is responsive at the same breakpoints as the captured layout:
    // a viewport 1536 layout px or wider widens both dock columns; below 1024
    // the dock stacks into a single 272px column, matching the 0.1 build's
    // below-lg single-column layout.
    let wide_layout = window.viewport_size().width >= px(1536.0);
    let narrow_layout = window.viewport_size().width < px(NARROW_LAYOUT_W);
    let stacked =
        state.read(cx).right_dock_layout == crate::state::RightDockLayout::Stacked || narrow_layout;
    let dock_w = if stacked {
        if wide_layout {
            STACKED_W_WIDE
        } else {
            STACKED_W
        }
    } else if wide_layout {
        DOCK_W_WIDE
    } else {
        DOCK_W
    };
    let (active_tool, selected_layer_name) = {
        let s = state.read(cx);
        (
            s.active_tool,
            if s.selected_layers.is_empty() {
                None
            } else {
                s.layers
                    .iter()
                    .find(|row| row.id == s.selected_layer)
                    .map(|row| row.name.clone())
            },
        )
    };
    let document_size = canvas.map(|image| image.dimensions());
    if !has_document || canvas.is_none() {
        canvas_bounds.set(None);
    }
    let zoom_percent = canvas.and_then(|image| {
        let (doc_w, doc_h) = image.dimensions();
        let concrete = camera.or_else(|| {
            let bounds = canvas_bounds.get()?;
            Camera::fit(
                bounds.size.width.into(),
                bounds.size.height.into(),
                doc_w as f32,
                doc_h as f32,
            )
        })?;
        Some((concrete.zoom * 100.).round() as u32)
    });

    // Outer BG fill — full window, the editor background (`#171717`).
    let brush_away_state = state.clone();
    let brush_away_capture = state.clone();
    let brush_away_canvas = canvas_bounds.clone();
    v_flex()
        .id("workspace-root")
        .size_full()
        .bg(color::BG)
        .when_some(
            crate::i18n::locale().font_fallbacks(),
            |mut root, fallbacks| {
                root.text_style().font_fallbacks = Some(gpui_kit::FontFallbacks::from_fonts(
                    fallbacks
                        .iter()
                        .map(|family| (*family).to_owned())
                        .collect(),
                ));
                root
            },
        )
        .on_key_down(
            cx.listener(|app, event: &gpui_kit::KeyDownEvent, window, cx| {
                app.workspace_space_down(event, window, cx);
                app.workspace_rename_shortcut(event, window, cx);
                app.workspace_escape_popovers(event, cx);
            }),
        )
        .on_key_up(
            cx.listener(|app, event: &gpui_kit::KeyUpEvent, _window, cx| {
                app.workspace_space_up(event, cx);
            }),
        )
        // Capture phase: a click on a control that stops propagation still
        // dismisses the menu. Canvas presses stay on the bubble path so the
        // canvas can consume the dismissing click without painting.
        .capture_any_mouse_down(cx.listener(
            move |app, event: &gpui_kit::MouseDownEvent, window, cx| {
                app.note_floating_panels_at_press(cx);
                // Commit an inline numeric or crop edit on a press outside its field bounds.
                if let Some(id) = app.state.read(cx).num_field.as_ref().map(|field| field.id) {
                    let inside = cx
                        .default_global::<crate::text_edit::ActiveTextLayoutGlobal>()
                        .0
                        .borrow()
                        .contains_target(
                            crate::text_edit::ActiveTextTarget::NumField(id),
                            event.position,
                        );
                    if !inside {
                        app.commit_num_field(cx);
                        app.release_field_focus(window, cx);
                    }
                }
                if app.state.read(cx).crop.edit.is_some() {
                    let inside = cx
                        .default_global::<crate::text_edit::ActiveTextLayoutGlobal>()
                        .0
                        .borrow()
                        .contains_target(
                            crate::text_edit::ActiveTextTarget::CropEdit,
                            event.position,
                        );
                    if !inside {
                        app.crop_commit_edit(cx);
                        app.release_field_focus(window, cx);
                    }
                }
                // Commit an inline rename on a press outside its field; the canvas consumes its own.
                if app.state.read(cx).rename_layer.is_some() {
                    let inside = app
                        .state
                        .read(cx)
                        .bounds
                        .rename_field
                        .get()
                        .is_some_and(|bounds| bounds.contains(&event.position));
                    let on_canvas = brush_away_canvas
                        .get()
                        .is_some_and(|bounds| bounds.contains(&event.position));
                    if !inside && !on_canvas {
                        app.commit_rename_layer_reporting(cx);
                    }
                }
                if brush_away_capture.read(cx).brush_menu.is_none() {
                    return;
                }
                let inside = brush_away_capture
                    .read(cx)
                    .bounds
                    .brush_menu_panel
                    .get()
                    .is_some_and(|bounds| bounds.contains(&event.position));
                let on_canvas = brush_away_canvas
                    .get()
                    .is_some_and(|bounds| bounds.contains(&event.position));
                if !inside && !on_canvas {
                    app.close_brush_menu(cx);
                }
            },
        ))
        .on_mouse_down(
            gpui_kit::MouseButton::Left,
            cx.listener(move |app, event: &gpui_kit::MouseDownEvent, _window, cx| {
                if brush_away_state.read(cx).brush_menu.is_none() {
                    return;
                }
                let inside = brush_away_state
                    .read(cx)
                    .bounds
                    .brush_menu_panel
                    .get()
                    .is_some_and(|bounds| bounds.contains(&event.position));
                if !inside {
                    app.close_brush_menu(cx);
                }
            }),
        )
        // A trigger's own click toggle runs first; any panel left open then dismisses.
        .on_click(
            cx.listener(|app, event: &gpui_kit::ClickEvent, _window, cx| {
                app.dismiss_floating_panels_at(event.position(), cx);
            }),
        )
        .child(
            // AppTitleBar — 46px (title bar)
            div()
                .h(px(TITLEBAR_H))
                .child(title_bar::render(window, state, can_undo, can_redo, cx)),
        )
        .child(
            // The main row: takes the spare width, shrinks below its content.
            h_flex()
                .flex_1()
                .min_h(px(0.))
                .items_stretch()
                .bg(color::BG)
                .when(chrome_visible, |el| {
                    el.child(
                        // LeftToolRail — 52px, flex_none
                        div()
                            .w(px(RAIL_W))
                            .h_full()
                            .flex_none()
                            .bg(color::BG)
                            .child(tool_rail::render(state, cx)),
                    )
                })
                .child(
                    // The editor/dock row: stretches, shrinks, clipped to its box.
                    h_flex()
                        .flex_1()
                        .min_w(px(0.))
                        .items_stretch()
                        .overflow_hidden()
                        .child(
                            // The canvas column: stacked, stretches, may shrink.
                            v_flex()
                                .flex_1()
                                .min_w(px(0.))
                                .items_stretch()
                                .overflow_hidden()
                                .when(has_document, |el| {
                                    el.child(
                                        // DocumentTabsBar — 38px
                                        div().h(px(TABBAR_H)).child(document_tabs::render(
                                            state,
                                            &tabs,
                                            active_tab.as_deref(),
                                            window,
                                            cx,
                                        )),
                                    )
                                })
                                .when(has_document && chrome_visible, |el| {
                                    el.child(
                                        // OptionBar — 38px
                                        div().h(px(OPTIONBAR_H)).items_stretch().child(
                                            option_bar::render(
                                                state,
                                                f32::from(window.viewport_size().width)
                                                    - RAIL_W
                                                    - if dock_open { dock_w } else { 0.0 },
                                                committed_selection,
                                                has_copyable_selection,
                                                has_selection_clipboard,
                                                transform_readout,
                                                cx,
                                            ),
                                        ),
                                    )
                                })
                                .child(
                                    // CanvasViewport - flex_1, min_h_0. With a
                                    // document open, the display seam paints
                                    // it (`render/canvas_bridge`); without
                                    // one, the flat canvas colour stays. The
                                    // document itself is `photrez-core`'s
                                    // territory, not chrome.
                                    match (has_document, canvas) {
                                        (true, Some(canvas_image)) => {
                                            let doc_size = canvas_image.dimensions();
                                            v_flex()
                                                .relative()
                                                .flex_1()
                                                .min_h(px(0.0))
                                                .w_full()
                                                .overflow_hidden()
                                                .child(canvas_bridge::canvas_element_with_bounds(
                                                    canvas_image,
                                                    Rc::clone(&canvas_bounds),
                                                    camera,
                                                    Some(Rc::clone(&checker)),
                                                    overlay,
                                                    gpu_present,
                                                ))
                                                .child(canvas_hitbox(
                                                    Rc::clone(&canvas_bounds),
                                                    doc_size,
                                                    cursor,
                                                    focus_handle,
                                                    Rc::clone(&capture),
                                                    text_editing,
                                                    cx,
                                                ))
                                                .when_some(text_edit.clone(), |el, session| {
                                                    el.child(text_editor_overlay(
                                                        &session,
                                                        canvas_image,
                                                        camera,
                                                        &canvas_bounds,
                                                        text_transform.as_ref(),
                                                        cx,
                                                    ))
                                                })
                                                .when_some(hud, |el, hud| {
                                                    let origin = canvas_bounds
                                                        .get()
                                                        .map(|bounds| {
                                                            (
                                                                f32::from(bounds.origin.x),
                                                                f32::from(bounds.origin.y),
                                                            )
                                                        })
                                                        .unwrap_or((0.0, 0.0));
                                                    el.child(super::transform_hud::render(
                                                        hud, origin,
                                                    ))
                                                })
                                                .when_some(gradient_badge, |el, badge| {
                                                    let origin = canvas_bounds
                                                        .get()
                                                        .map(|bounds| {
                                                            (
                                                                f32::from(bounds.origin.x),
                                                                f32::from(bounds.origin.y),
                                                            )
                                                        })
                                                        .unwrap_or((0.0, 0.0));
                                                    el.child(super::gradient_badge::render(
                                                        badge, origin,
                                                    ))
                                                })
                                                .into_any_element()
                                        }
                                        _ => super::file_drop_surface::FileDropSurface::new(
                                            empty_state::render_live(cx),
                                            cx.weak_entity(),
                                        )
                                        .into_any_element(),
                                    },
                                ),
                        )
                        // RightDock — only when dock_open and the chrome shows
                        .when(dock_open && chrome_visible, |el| {
                            el.child(
                                div()
                                    .w(px(dock_w))
                                    .h_full()
                                    .flex_none()
                                    .bg(color::BG)
                                    .child(right_dock::render(
                                        state,
                                        canvas,
                                        navigator_preview,
                                        camera,
                                        zoom_percent,
                                        wide_layout,
                                        stacked,
                                        Rc::clone(&canvas_bounds),
                                        Rc::clone(&navigator_bounds),
                                        layer_thumbs,
                                        transform_readout,
                                        layers_tab_focus,
                                        history_tab_focus,
                                        cx,
                                    )),
                            )
                        }),
                ),
        )
        // Status bar — 24px, at the very bottom
        .when(chrome_visible, |el| {
            el.child(div().h(px(STATUSBAR_H)).child(status_bar::render(
                status_error.as_deref(),
                zoom_percent,
                document_size,
                active_tool,
                selection_shape,
                selected_layer_name.as_deref(),
                autosave_status,
                frame,
                status_tip,
                state,
                cx,
            )))
        })
        // Overlays last on the root: GPUI has no z_index, paint order is tree
        // order.
        .when(selection_flyout_open, |el| {
            el.child(tool_rail::render_flyout(state, selection_shape, cx))
        })
        .when_some(open_menu, |el, menu| {
            el.child(menus::render_open(
                state,
                menu,
                has_pixel_selection,
                has_copyable_selection,
                has_selection_clipboard,
                can_undo,
                can_redo,
                cx,
            ))
        })
        .when_some(context_menu, |el, position| {
            let (vw, vh) = (
                f32::from(window.viewport_size().width),
                f32::from(window.viewport_size().height),
            );
            let (x, y) = menus::clamp_popup(
                position.0,
                position.1,
                menus::CTX_W,
                menus::CANVAS_MENU_H,
                vw,
                vh,
            );
            el.child(menus::render_context(
                state,
                (x, y),
                has_pixel_selection,
                has_copyable_selection,
                has_selection_clipboard,
                cx,
            ))
        })
        .when_some(layer_context_menu, |el, (x, y, core_id)| {
            let multi = state.read(cx).selected_layers.len() > 1;
            let (vw, vh) = (
                f32::from(window.viewport_size().width),
                f32::from(window.viewport_size().height),
            );
            let h = if multi {
                menus::LAYER_MENU_MULTI_H
            } else {
                menus::LAYER_MENU_SINGLE_H
            };
            let (x, y) = menus::clamp_popup(x, y, menus::CTX_W, h, vw, vh);
            el.child(menus::render_layer_context(state, (x, y), core_id, cx))
        })
        .when_some(brush_menu, |el, _| {
            el.child(brush_menu::render(state, window, cx))
        })
        .when_some(active_dialog, |el, dialog| {
            el.child(dialogs::render_dialog(
                state,
                dialog,
                document_size,
                resize_focus,
                new_document_focus,
                dialog_focus,
                bridge_granted,
                window,
                cx,
            ))
        })
        .when(bridge_granted && active_dialog.is_none(), |el| {
            el.child(dialogs::bridge_granted_bar(cx))
        })
        .when(bridge_expired && active_dialog.is_none(), |el| {
            el.child(bridge_expired_bar(cx))
        })
        .when(
            color_picker_open && active_dialog.is_none() && loading.is_none(),
            |el| {
                el.child(color_picker::render(
                    state,
                    picker_focus,
                    Rc::clone(&color_picker_capture),
                    window.viewport_size(),
                    window,
                    cx,
                ))
            },
        )
        .when(loading.is_some(), |el| {
            let progress = match loading {
                Some(crate::state::LoadingState::Progress(fraction)) => Some(fraction),
                _ => None,
            };
            let left = if chrome_visible { RAIL_W } else { 0.0 };
            let right = if dock_open && chrome_visible {
                dock_w
            } else {
                0.0
            };
            el.child(loading::render(progress, left, right))
        })
        // A hovered rail button's own tooltip, painted here because the panel
        // overlaps the canvas and GPUI paints in tree order.
        .child(tooltips::render_live(state, window, cx))
        // Last child in the window-sized root: the host stacks at level 50
        // there, and GPUI paints in tree order, so anything appended earlier
        // sits under the dock (`views::toasts` module docs).
        .child({
            let (right_inset, bottom_inset) =
                toasts::canvas_insets(dock_open, chrome_visible, dock_w, STATUSBAR_H);
            toasts::render_live(state, right_inset, bottom_inset, cx)
        })
}

/// Transparent pointer surface over the canvas slot.
///
/// Its bounds are the same element bounds the display seam publishes, so the
/// handler maps through the exact fit placement that was painted.
/// The in-place text editor: a panel anchored at the layer's document origin.
/// The overlay draws the live buffer on the layer's own metrics so typing is
/// WYSIWYG, and the hint strip is the text editor's key legend.
fn text_editor_overlay(
    session: &crate::state::TextEditSession,
    canvas: &CanvasImage,
    camera: Option<Camera>,
    bounds: &Rc<Cell<Option<Bounds<Pixels>>>>,
    layer_transform: Option<&photrez_core::document::content::Transform2D>,
    cx: &Context<crate::app::App>,
) -> impl IntoElement {
    let mut left = 0.0f32;
    let mut top = 0.0f32;
    let mut zoom = 1.0f32;
    let (scale_x, scale_y) = layer_transform
        .map(|transform| {
            (
                transform.scale_x.abs() as f32,
                transform.scale_y.abs() as f32,
            )
        })
        .unwrap_or((1.0, 1.0));
    let origin_doc = layer_transform
        .map(|transform| {
            crate::app::transform_geometry::layer_local_to_document(
                0.0,
                0.0,
                transform,
                f64::from(session.preview.0),
                f64::from(session.preview.1),
            )
        })
        .map(|point| (point.x, point.y))
        .unwrap_or((session.doc_x, session.doc_y));
    if let Some(bounds) = bounds.get() {
        let (doc_w, doc_h) = canvas.dimensions();
        if let Some((page_x, page_y, page_w, _)) = canvas_bridge::camera_placement(
            bounds.size.width.into(),
            bounds.size.height.into(),
            doc_w as f32,
            doc_h as f32,
            camera,
        ) {
            zoom = page_w / doc_w as f32;
            left = page_x + origin_doc.0 as f32 * zoom;
            top = page_y + origin_doc.1 as f32 * zoom;
        }
    }
    let font_size = (session.data.font_size as f32) * zoom * scale_y;
    let box_w = (session.preview.0 as f32) * zoom * scale_x;
    let box_h = (session.preview.1 as f32) * zoom * scale_y;
    let line_height = (session.data.line_height * session.data.font_size) as f32 * zoom * scale_y;
    let mut data = session.data.clone();
    data.content = session.content.clone();
    let lines = photrez_core::render::layout_text(&data, Some(crate::INTER)).unwrap_or_default();
    let selection = session
        .selection_anchor
        .filter(|anchor| *anchor != session.caret)
        .map(|anchor| (anchor.min(session.caret), anchor.max(session.caret)));
    let caret_line = lines
        .iter()
        .find(|line| session.caret >= line.start && session.caret <= line.end)
        .or_else(|| lines.last());
    let caret_x = caret_line.map_or(0.0, |line| line.caret_x(session.caret));
    let caret_top = caret_line.map_or(0.0, |line| line.top);
    let mut editor_children: Vec<gpui_kit::AnyElement> = Vec::new();
    if let Some((start, end)) = selection {
        for line in &lines {
            if end < line.start || start > line.end {
                continue;
            }
            let x0 = line.caret_x(start.clamp(line.start, line.end));
            let x1 = line.caret_x(end.clamp(line.start, line.end));
            editor_children.push(
                div()
                    .absolute()
                    .left(px(x0 * zoom * scale_x))
                    .top(px(line.top * zoom * scale_y))
                    .w(px((x1 - x0).max(1.0) * zoom * scale_x))
                    .h(px(line_height.max(1.0)))
                    .bg(color::ACCENT.opacity(0.3))
                    .into_any_element(),
            );
        }
    }
    editor_children.push(
        div()
            .absolute()
            .left(px(caret_x * zoom * scale_x))
            .top(px(caret_top * zoom * scale_y))
            .w(px(1.5))
            .h(px(line_height.max(font_size).max(1.0)))
            .bg(color::ACCENT)
            .with_animation(
                "text-editor-caret",
                gpui_kit::Animation::new(std::time::Duration::from_millis(1000)).repeat_synced(),
                |element, progress| element.opacity(if progress < 0.5 { 1.0 } else { 0.0 }),
            )
            .into_any_element(),
    );
    div()
        .id("text-editor")
        .test_support()
        .absolute()
        .left(px(left - RING))
        .top(px(top - RING))
        .flex()
        .flex_col()
        .items_start()
        .child(
            // The edit box's double ring: 2px blue outside 1px black.
            // A GPUI drop shadow fills its rect instead of cutting a ring, and
            // this box has no fill to hide that, so the bands are borders on two
            // wrappers around the box. They add RING on every side, so the
            // overlay's origin and the hint strip's offsets shift back by it.
            div()
                .border_2()
                .border_color(gpui_kit::hsla(0., 0., 1., 0.4))
                .rounded(px(6.0))
                .child(
                    div()
                        .border_1()
                        .border_color(gpui_kit::hsla(0., 0., 0., 0.8))
                        .rounded(px(4.0))
                        .child(
                            div()
                                .id("text-editor-box")
                                .test_support()
                                .relative()
                                .w(px(box_w.max(24.0)))
                                .h(px(box_h.max(font_size + 12.0)))
                                .rounded(px(3.0))
                                .border_1()
                                .border_color(color::ACCENT)
                                .cursor(gpui_kit::CursorStyle::IBeam)
                                .on_mouse_down(
                                    gpui_kit::MouseButton::Left,
                                    cx.listener(
                                        |app, event: &gpui_kit::MouseDownEvent, _window, cx| {
                                            app.text_edit_pointer_down(
                                                event.position,
                                                event.click_count,
                                                cx,
                                            );
                                        },
                                    ),
                                )
                                .on_mouse_move(cx.listener(
                                    |app, event: &gpui_kit::MouseMoveEvent, _window, cx| {
                                        if event.pressed_button == Some(gpui_kit::MouseButton::Left)
                                        {
                                            app.text_edit_pointer_move(event.position, cx);
                                        }
                                    },
                                ))
                                .on_mouse_up(
                                    gpui_kit::MouseButton::Left,
                                    cx.listener(|app, _: &gpui_kit::MouseUpEvent, _window, _cx| {
                                        app.text_edit_pointer_up();
                                    }),
                                )
                                .children(editor_children),
                        ),
                ),
        )
        .child(
            h_flex()
                .id("text-editor-hint")
                .test_support()
                .mt(px(12.0 - RING))
                .ml(px((font_size
                    * 0.5
                    * session.content.chars().count() as f32
                    + 12.0
                    - HINT_W)
                    / 2.0
                    + RING))
                .w(px(HINT_W))
                .justify_center()
                .items_center()
                .gap(px(6.0))
                .rounded(px(3.0))
                .border_1()
                .border_color(color::FIELD_BORDER)
                .bg(color::PANEL)
                .px(px(8.0))
                .py(px(2.0))
                .font_family(crate::components::ui::FONT_UI)
                .text_size(px(10.0))
                .text_color(color::TEXT_DIM)
                .child(
                    h_flex()
                        .gap(px(4.0))
                        .child(
                            div()
                                .font_weight(gpui_kit::FontWeight(600.))
                                .text_color(color::TEXT)
                                .child("\u{21b5}"), // i18n-exempt: keyboard glyph in the overlay legend
                        )
                        .child("Newline"), // i18n-exempt: overlay legend
                )
                .child(div().text_color(color::TEXT_DIM).child("\u{00b7}")) // i18n-exempt: legend separator glyph
                .child(
                    h_flex()
                        .gap(px(4.0))
                        .child(
                            div()
                                .font_weight(gpui_kit::FontWeight(600.))
                                .text_color(color::ACCENT)
                                .child(menus::shortcut_label(
                                    "Ctrl+Enter",
                                    cfg!(target_os = "macos"),
                                )), // i18n-exempt: keyboard token in the overlay legend
                        )
                        .child("Commit"), // i18n-exempt: overlay legend
                )
                // i18n-exempt: legend separator glyph
                .child(div().text_color(color::TEXT_DIM).child("\u{00b7}")) // i18n-exempt: legend separator glyph
                .child(
                    h_flex()
                        .gap(px(4.0))
                        .child(
                            div()
                                .font_weight(gpui_kit::FontWeight(600.))
                                .text_color(color::TEXT)
                                .child("Esc"), // i18n-exempt: keyboard token in the overlay legend
                        )
                        .child("Cancel"), // i18n-exempt: overlay legend
                ),
        )
}

fn canvas_hitbox(
    bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    doc_size: (u32, u32),
    cursor: crate::input_policy::CursorPolicy,
    focus_handle: &gpui_kit::FocusHandle,
    capture: Rc<Cell<Option<gpui_kit::HitboxId>>>,
    text_editing: bool,
    cx: &mut Context<crate::app::App>,
) -> impl IntoElement {
    let hitbox = div()
        .id("canvas-hitbox")
        .test_support()
        .track_focus(focus_handle)
        .key_context(if text_editing { "TextEdit" } else { "Canvas" })
        .on_key_down(
            cx.listener(|app: &mut crate::app::App, event, _window, cx| {
                app.canvas_space_down(event, cx)
            }),
        )
        .on_key_up(
            cx.listener(|app: &mut crate::app::App, event, _window, cx| {
                app.canvas_space_up(event, cx)
            }),
        )
        .on_modifiers_changed(cx.listener(
            |app: &mut crate::app::App, event: &gpui_kit::ModifiersChangedEvent, _window, cx| {
                app.canvas_modifiers_changed(event.modifiers, cx)
            },
        ))
        .on_hover(cx.listener({
            let hover_capture = Rc::clone(&capture);
            move |app, hovered: &bool, window, cx| {
                if !hovered
                    && !(super::canvas_surface::owns_capture(window, &hover_capture)
                        && app.canvas_drag_active())
                {
                    app.canvas_hover_end(cx);
                }
            }
        }))
        .on_mouse_up(
            gpui_kit::MouseButton::Left,
            cx.listener(
                |app: &mut crate::app::App, _: &gpui_kit::MouseUpEvent, _window, cx| {
                    app.clear_layer_drag_and_hover(cx);
                },
            ),
        )
        .on_scroll(
            cx.listener(|app: &mut crate::app::App, event, _window, cx| {
                app.canvas_scroll(event, cx)
            }),
        )
        .on_drop::<crate::app::cross_doc::LayerDragPayload>({
            let drop_bounds = Rc::clone(&bounds);
            cx.listener(
                move |app: &mut crate::app::App,
                      payload: &crate::app::cross_doc::LayerDragPayload,
                      window,
                      cx| {
                    let at = crate::app::canvas_doc_coords_free(
                        window.mouse_position(),
                        &drop_bounds,
                        doc_size,
                        app.active_camera(),
                    )
                    .unwrap_or((doc_size.0 as f64 / 2.0, doc_size.1 as f64 / 2.0));
                    if let Ok(doc_id) = app.active_doc_id() {
                        app.apply_layer_drag(
                            payload,
                            crate::app::cross_doc::LayerDropTarget::Canvas { doc_id, at },
                            window.modifiers().alt,
                            cx,
                        );
                    }
                },
            )
        })
        .absolute()
        .inset(px(0.0));
    // No focus ring on the canvas: it is a direct-manipulation surface, not a
    // control, so keyboard shortcuts must not outline the viewport. Focus
    // tracking stays for the Canvas key context and shortcut routing.
    #[cfg(not(windows))]
    let hitbox = match cursor {
        crate::input_policy::CursorPolicy::SystemDefault
        | crate::input_policy::CursorPolicy::Rotate => hitbox,
        crate::input_policy::CursorPolicy::Crosshair => {
            hitbox.cursor(gpui_kit::CursorStyle::Crosshair)
        }
        crate::input_policy::CursorPolicy::Text => hitbox.cursor(gpui_kit::CursorStyle::IBeam),
        crate::input_policy::CursorPolicy::Grabbing => {
            hitbox.cursor(gpui_kit::CursorStyle::ClosedHand)
        }
        crate::input_policy::CursorPolicy::Cloning => {
            hitbox.cursor(gpui_kit::CursorStyle::DragCopy)
        }
        crate::input_policy::CursorPolicy::OpenHand => {
            hitbox.cursor(gpui_kit::CursorStyle::OpenHand)
        }
        crate::input_policy::CursorPolicy::ResizeNwse => {
            hitbox.cursor(gpui_kit::CursorStyle::ResizeUpLeftDownRight)
        }
        crate::input_policy::CursorPolicy::ResizeNesw => {
            hitbox.cursor(gpui_kit::CursorStyle::ResizeUpRightDownLeft)
        }
        crate::input_policy::CursorPolicy::ResizeEw => {
            hitbox.cursor(gpui_kit::CursorStyle::ResizeLeftRight)
        }
        crate::input_policy::CursorPolicy::ResizeNs => {
            hitbox.cursor(gpui_kit::CursorStyle::ResizeUpDown)
        }
        crate::input_policy::CursorPolicy::NotAllowed => {
            hitbox.cursor(gpui_kit::CursorStyle::OperationNotAllowed)
        }
    };
    #[cfg(windows)]
    let _ = cursor;
    crate::views::canvas_surface::CanvasPointerSurface::new(
        hitbox,
        cx.weak_entity(),
        bounds,
        capture,
        doc_size,
    )
}

#[cfg(test)]
mod tests {
    #[cfg(feature = "agent-bridge")]
    #[test]
    fn bridge_renew_is_a_keyboard_accessible_button() {
        // Both expired-bar strings resolve from the active locale's consent catalog.
        // The button stays keyboard accessible and only opens the consent dialog.
        // It does not renew the grant on its own.
        let source = include_str!("workspace.rs");
        let bar = source
            .split("fn bridge_expired_bar")
            .nth(1)
            .expect("expired bar")
            .split("/// Render the full shell")
            .next()
            .expect("expired bar body");
        assert!(bar.contains("Button::new(\"bridge-renew\")"));
        assert!(bar.contains("rust_i18n::t!(\"dialogs.agentConsent.expired\")"));
        assert!(bar.contains(".label(rust_i18n::t!(\"dialogs.agentConsent.renewAccess\"))"));
        assert!(bar.contains("DialogId::AgentConsent"));
    }
}
