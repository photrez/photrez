use gpui_kit::base::h_flex;
use gpui_kit::component::Icon;
use gpui_kit::prelude::*;
use gpui_kit::{FontWeight, Point, TestSupportExt, Window, div, px};

use crate::components::ui;
use crate::i18n::t;
use crate::icons;
use crate::state::RightDockLayout;
use crate::tokens::color;
use crate::views::option_bar::controls::tooltip;

use gpui_kit::Div;

/// Baseline: 38px border-box, 37px tab at y=46..82, and option bar at y=84.
const BAR_H: f32 = 38.0;

const GAP_2: f32 = 8.0;

const TAB_PAD_L: f32 = 12.0;

const TAB_PAD_R: f32 = 6.0;

const TAB_TEXT: f32 = 11.5;

const TAB_LABEL_MAX_W: f32 = 196.0;

const CLOSE_BTN: f32 = 24.0;

const CLOSE_ICON: f32 = 13.0;

const CLOSE_RADIUS: f32 = 4.0;

const UNDERLINE_H: f32 = 2.0;

const NEW_TAB_W: f32 = 44.0;

const NEW_TAB_ICON: f32 = 18.0;

const CLUSTER_PAD_L: f32 = 8.0;

const CLUSTER_PAD_R: f32 = 16.0;

const RADIUS_4: f32 = 4.0;

const EXPORT_H: f32 = 28.0;

const EXPORT_PX: f32 = 12.0;

const EXPORT_TEXT: f32 = 12.5;

const EXPORT_ICON: f32 = 14.0;

/// Resolves to `"Export…"` in the English catalogue.
const EXPORT_LABEL_KEY: &str = "menus.items.export";

/// Return the visible tab covering `position`, clipped to the scrollable tab-strip viewport.
pub(crate) fn tab_at_point(
    position: Point<gpui_kit::Pixels>,
    strip_bounds: Option<gpui_kit::Bounds<gpui_kit::Pixels>>,
    tab_bounds: &[(String, gpui_kit::Bounds<gpui_kit::Pixels>)],
) -> Option<String> {
    let strip = strip_bounds?;
    if !strip.contains(&position) {
        return None;
    }
    tab_bounds
        .iter()
        .find(|(_, bounds)| bounds.contains(&position))
        .map(|(doc_id, _)| doc_id.clone())
}

/// Baseline tab: x=52, y=46, 89.86×37px; the strip fills the 781px editor column.
/// The strip is #141414, the active tab #171717, and borders #333333.
pub fn render(
    state: &gpui_kit::Entity<crate::state::AppState>,
    tabs: &[crate::state::TabRow],
    active_id: Option<&str>,
    window: &gpui_kit::Window,
    cx: &Context<crate::app::App>,
) -> impl IntoElement {
    let (strip_bounds, tab_bounds) = {
        let s = state.read(cx);
        (s.bounds.tab_strip.clone(), s.bounds.document_tabs.clone())
    };
    let mut strip = h_flex()
        .h(px(BAR_H))
        .flex_shrink_0()
        .items_center()
        .justify_between()
        .border_b_1()
        // Global borders paint #333333, not the #2e2e2e divider token.
        .border_color(color::BORDER)
        .bg(color::TOPBAR)
        // Inter is required for the measured 89.86px "Baseline" tab width.
        .font_family(ui::FONT_UI)
        // The scroll goes after the clip wrapper, which would override it.
        .child(crate::views::option_bar::SelectPanelSurface::new(
            ui::clip(tab_list(state, tabs, active_id, tab_bounds, cx)).overflow_x_scroll(),
            strip_bounds,
        ));
    if tabs.len() >= OVERFLOW_AT {
        strip = strip.child(overflow_button(state, tabs, active_id, cx));
    }
    strip
        .child(new_tab_button(cx))
        .child(ui::pin(cluster(state, window, cx)))
}

/// Tab count at which the strip offers the full tab list; it scrolls below.
pub(crate) const OVERFLOW_AT: usize = 6;

/// The compact tab-list dropdown: every open tab, the active one marked.
fn overflow_button(
    state: &gpui_kit::Entity<crate::state::AppState>,
    tabs: &[crate::state::TabRow],
    active_id: Option<&str>,
    cx: &Context<crate::app::App>,
) -> impl IntoElement {
    let open = state.read(cx).open_select == Some("tab-overflow");
    let active = tabs
        .iter()
        .position(|tab| active_id == Some(tab.doc_id.as_str()))
        .unwrap_or(0);
    let names: Vec<String> = tabs.iter().map(|tab| tab.name.clone()).collect();
    let count = tabs.len();
    let mut button = h_flex()
        .id("tab-overflow")
        .test_support()
        .relative()
        .w(px(28.0))
        .h(px(28.0))
        .flex_none()
        .items_center()
        .justify_center()
        .rounded(px(RADIUS_4))
        .aria_label(t("menus.items.openTabs"))
        .hover(|s| s.bg(color::WHITE_45))
        .active(|s| s.bg(ui::PRESS_FILL))
        .on_click(
            cx.listener(move |app, _: &gpui_kit::ClickEvent, window, cx| {
                app.toggle_select("tab-overflow", active, count, window, cx);
            }),
        )
        .child(
            Icon::default()
                .data(icons::CHEVRON_DOWN)
                .size(px(16.0))
                .text_color(color::ICON),
        );
    if open {
        button = button.child(gpui_kit::deferred(
            crate::views::option_bar::SelectPanelSurface::new(
                crate::views::option_bar::controls::floating_options_panel(
                    "tab-overflow",
                    &names,
                    active,
                    BAR_H + 4.0,
                    0.0,
                    210.0,
                    cx,
                ),
                state.read(cx).bounds.select_panel.clone(),
            ),
        ));
    }
    button
}

/// Tab roles, keyboard order, and wheel navigation are not implemented.
fn tab_list(
    state: &gpui_kit::Entity<crate::state::AppState>,
    tabs: &[crate::state::TabRow],
    active_id: Option<&str>,
    tab_bounds: crate::state::TabBoundsCell,
    cx: &Context<crate::app::App>,
) -> gpui_kit::Stateful<Div> {
    let doc_ids: Vec<String> = tabs.iter().map(|row| row.doc_id.clone()).collect();
    h_flex()
        .on_children_prepainted(move |children, _, _| {
            let mut entries = tab_bounds.borrow_mut();
            entries.clear();
            for (doc_id, bounds) in doc_ids.iter().zip(children.iter()) {
                entries.push((doc_id.clone(), *bounds));
            }
        })
        .id("document-tab-list")
        .self_stretch()
        .items_stretch()
        .flex_1()
        .min_w(px(0.))
        .children(tabs.iter().map(|tab_row| {
            let active = active_id == Some(tab_row.doc_id.as_str());
            tab(state, tab_row, active, cx)
        }))
}

fn tab(
    state: &gpui_kit::Entity<crate::state::AppState>,
    tab_row: &crate::state::TabRow,
    active: bool,
    cx: &Context<crate::app::App>,
) -> impl IntoElement {
    let doc_id = tab_row.doc_id.clone();
    let click_id = tab_row.doc_id.clone();
    let close_id = tab_row.doc_id.clone();
    let drop_id = tab_row.doc_id.clone();
    let ghost_name = tab_row.name.clone();
    let drag_states = {
        let s = state.read(cx);
        let hover_target = s.layer_drag_hover_tab.as_deref();
        (
            s.layer_drag_active && !active && hover_target != Some(tab_row.doc_id.as_str()),
            hover_target == Some(tab_row.doc_id.as_str()),
        )
    };
    let (dimmed, drag_over) = drag_states;
    h_flex()
        // The underline anchors to this tab's padding box.
        .relative()
        .id(format!("document-tab-{}", tab_row.doc_id))
        .test_support()
        .aria_selected(active)
        .aria_label(tab_row.name.clone())
        .flex_shrink_0()
        .items_center()
        .gap(px(GAP_2))
        .pl(px(TAB_PAD_L))
        .pr(px(TAB_PAD_R))
        .border_r_1()
        .border_color(color::BORDER)
        .when(active, |el| el.bg(color::BG))
        .when(!active, |el| el.hover(|s| s.bg(color::WHITE_5)))
        // The inset ring highlights the drop target without shifting layout.
        .when(dimmed, |el| el.opacity(0.35))
        .when(drag_over, |el| {
            el.shadow(vec![ui::inset_ring(color::ACCENT)])
        })
        .on_click(
            cx.listener(move |app, _: &gpui_kit::ClickEvent, _window, cx| {
                let _ = app.activate_document(&click_id, cx);
            }),
        )
        .on_drag(
            doc_id.clone(),
            move |_: &String, _: Point<gpui_kit::Pixels>, _: &mut Window, cx| {
                cx.new(|_| TabDragGhost {
                    name: ghost_name.clone(),
                })
            },
        )
        .on_hover({
            let hover_id = tab_row.doc_id.clone();
            cx.listener(
                move |app: &mut crate::app::App, hovered: &bool, _window, cx| {
                    app.tab_hover_drag(hovered, &hover_id, cx);
                },
            )
        })
        // GPUI suppresses `on_hover` during drags, so drag-move must arm the timer too.
        .on_drag_move::<crate::app::cross_doc::LayerDragPayload>({
            let drag_hover_id = tab_row.doc_id.clone();
            cx.listener(
                move |app: &mut crate::app::App,
                      event: &gpui_kit::DragMoveEvent<crate::app::cross_doc::LayerDragPayload>,
                      _window,
                      cx| {
                    let hovered = event.bounds.contains(&event.event.position);
                    app.tab_drag_move_hover(hovered, &drag_hover_id, cx);
                },
            )
        })
        .on_drop::<String>(cx.listener(
            move |app, from: &String, _window, cx: &mut Context<crate::app::App>| {
                app.move_document_tab(from, &drop_id, cx);
            },
        ))
        .on_drop::<crate::app::cross_doc::LayerDragPayload>({
            let target_doc = tab_row.doc_id.clone();
            cx.listener(
                move |app,
                      payload: &crate::app::cross_doc::LayerDragPayload,
                      window,
                      cx: &mut Context<crate::app::App>| {
                    app.clear_layer_drag_and_hover(cx);
                    app.apply_layer_drag(
                        payload,
                        crate::app::cross_doc::LayerDropTarget::Tab {
                            doc_id: target_doc.clone(),
                        },
                        window.modifiers().alt,
                        cx,
                    );
                },
            )
        })
        .child(tab_label(&tab_row.name, tab_row.dirty, active))
        .child(close_tab_button(close_id, cx))
        .when(active, |el| el.child(active_underline()))
}

fn tab_label(name: &str, dirty: bool, active: bool) -> impl IntoElement {
    h_flex()
        .items_center()
        .gap(px(6.0))
        .when(dirty, |row| {
            row.child(
                div()
                    .size(px(6.0))
                    .flex_none()
                    .rounded_full()
                    .bg(color::ACCENT),
            )
        })
        .child(
            div()
                .max_w(px(TAB_LABEL_MAX_W))
                .overflow_hidden()
                .text_ellipsis()
                .whitespace_nowrap()
                .text_size(px(TAB_TEXT))
                .font_weight(FontWeight(500.))
                .text_color(if active { color::TEXT } else { color::TEXT_DIM })
                .child(name.to_owned()),
        )
}

fn close_tab_button(doc_id: String, cx: &Context<crate::app::App>) -> impl IntoElement {
    h_flex()
        // GPUI needs an id for hover hit testing.
        .id(format!("close-tab-{doc_id}"))
        .test_support()
        .size(px(CLOSE_BTN))
        .flex_none()
        .items_center()
        .justify_center()
        .rounded(px(CLOSE_RADIUS))
        .text_color(color::TEXT_DIM)
        .hover(|s| s.bg(ui::HOVER_FILL).text_color(color::TEXT))
        .active(|s| s.bg(ui::PRESS_FILL))
        .on_click(
            cx.listener(move |app, _: &gpui_kit::ClickEvent, _window, cx| {
                cx.stop_propagation();
                app.close_document_tab(&doc_id, cx);
            }),
        )
        .child(Icon::default().data(icons::X).size(px(CLOSE_ICON)))
}

/// The 2px #F28E42 underline spans x=52..140 and y=81..82; the border at x=141 is #333333.
/// Taffy offsets absolute children by the border, so the 0px inset reaches the padding edge.
fn active_underline() -> impl IntoElement {
    div()
        .absolute()
        .left(px(0.))
        .right(px(0.))
        .bottom(px(0.))
        .h(px(UNDERLINE_H))
        .bg(color::ACCENT)
}

/// The 44px icon-only button has an accessible name and opens the New Document dialog.
/// Transform cancellation and full-workspace limits have no native counterpart.
fn new_tab_button(cx: &Context<crate::app::App>) -> impl IntoElement {
    h_flex()
        .id("new-document")
        .test_support()
        .w(px(NEW_TAB_W))
        .self_stretch()
        // The id makes this Stateful<Div>, so pin it here.
        .flex_none()
        .items_center()
        .justify_center()
        .aria_label(t("menus.items.newDocument"))
        .border_l_1()
        .border_color(color::BORDER)
        .text_color(color::ICON)
        .hover(|s| s.bg(color::WHITE_5).text_color(color::TEXT))
        .active(|s| s.bg(ui::PRESS_FILL))
        .on_click(cx.listener(
            |app, _: &gpui_kit::ClickEvent, _window, cx: &mut Context<crate::app::App>| {
                app.open_new_document(cx);
            },
        ))
        .child(Icon::default().data(icons::PLUS).size(px(NEW_TAB_ICON)))
}

fn tab_icon_button(id: &'static str) -> gpui_kit::Stateful<Div> {
    h_flex()
        .id(id)
        .w(px(28.0))
        .h(px(28.0))
        .items_center()
        .justify_center()
        .rounded(px(RADIUS_4))
        .flex_none()
        .hover(|s| s.bg(color::WHITE_45))
        .active(|s| s.bg(ui::PRESS_FILL))
}

/// The 28px dock-close control appears below 1024px and hides the right dock.
fn dock_close_button(
    state: &gpui_kit::Entity<crate::state::AppState>,
    cx: &Context<crate::app::App>,
) -> impl IntoElement {
    let state_for_click = state.clone();
    let button = tab_icon_button("tab-dock-close")
        .test_support()
        .aria_label(t("menus.items.hideSidePanels"))
        .on_click(cx.listener(
            move |_app, _event, _window, cx: &mut Context<crate::app::App>| {
                state_for_click.update(cx, |s, _| s.dock_open = false);
                cx.notify();
            },
        ))
        .child(
            Icon::default()
                .data(icons::X)
                .size(px(16.0))
                .text_color(color::ICON),
        );
    tooltip(
        state,
        "tab-dock-close",
        t("menus.items.hideSidePanels"),
        None,
        cx,
        button,
    )
}

/// At 1366px, the hidden dock-close control leaves the cluster at 153px.
fn cluster(
    state: &gpui_kit::Entity<crate::state::AppState>,
    window: &gpui_kit::Window,
    cx: &Context<crate::app::App>,
) -> Div {
    h_flex()
        .self_stretch()
        .flex_shrink_0()
        .items_center()
        .gap(px(GAP_2))
        .pl(px(CLUSTER_PAD_L))
        .pr(px(CLUSTER_PAD_R))
        .border_l_1()
        .border_color(color::BORDER)
        .child(layout_toggle_button(state, cx))
        .child(export_button(state, cx))
        .when(window.viewport_size().width < px(1024.0), |cluster| {
            cluster.child(dock_close_button(state, cx))
        })
}

/// The 28px toggle switches dock layout and uses the accent icon in stacked mode.
fn layout_toggle_button(
    state: &gpui_kit::Entity<crate::state::AppState>,
    cx: &Context<crate::app::App>,
) -> impl IntoElement {
    let stacked = state.read(cx).right_dock_layout == RightDockLayout::Stacked;
    let button = tab_icon_button("tab-dock-layout")
        .test_support()
        .aria_label(t(if stacked {
            "panels.switchToSideBySide"
        } else {
            "panels.switchToStacked"
        }))
        .on_click(cx.listener(
            |app, _: &gpui_kit::ClickEvent, _window, cx: &mut Context<crate::app::App>| {
                app.toggle_dock_layout(cx);
            },
        ))
        .child(
            Icon::default()
                .data(icons::COLUMNS)
                .size(px(16.0))
                .text_color(if stacked { color::ACCENT } else { color::ICON }),
        );
    tooltip(
        state,
        "tab-dock-layout",
        t(if stacked {
            "panels.switchToSideBySide"
        } else {
            "panels.switchToStacked"
        }),
        None,
        cx,
        button,
    )
}

/// The content-driven button measures 92px at x=725..816 and opens the export menu.
/// Quick exports preset a format; "Export As" uses the approved, user-picked save path.
fn export_button(
    state: &gpui_kit::Entity<crate::state::AppState>,
    cx: &Context<crate::app::App>,
) -> impl IntoElement {
    let open = state.read(cx).open_select == Some("tab-export");
    let mut button = h_flex()
        .id("export-button")
        .test_support()
        .relative()
        .h(px(EXPORT_H))
        .flex_shrink_0()
        .items_center()
        .gap(px(GAP_2))
        .rounded(px(RADIUS_4))
        .border_1()
        .border_color(color::BORDER)
        .px(px(EXPORT_PX))
        .text_size(px(EXPORT_TEXT))
        .text_color(color::TEXT)
        .hover(|s| s.bg(color::WHITE_45))
        .active(|s| s.bg(ui::PRESS_FILL))
        .on_click(cx.listener(
            |app, _: &gpui_kit::ClickEvent, window, cx: &mut Context<crate::app::App>| {
                app.toggle_select("tab-export", 0, 4, window, cx);
            },
        ))
        .child(t(EXPORT_LABEL_KEY))
        .child(
            Icon::default()
                .data(icons::CHEVRON_DOWN)
                .size(px(EXPORT_ICON))
                .text_color(color::TEXT_DIM),
        );
    if open {
        let options = [
            t("menus.items.quickExportPng").to_string(),
            t("menus.items.quickExportJpg").to_string(),
            t("menus.items.quickExportWebp").to_string(),
            t("menus.items.exportAs").to_string(),
        ];
        button = button.child(gpui_kit::deferred(
            crate::views::option_bar::SelectPanelSurface::new(
                crate::views::option_bar::controls::floating_options_panel_right(
                    "tab-export",
                    &options,
                    0,
                    EXPORT_H + 4.0,
                    210.0,
                    cx,
                ),
                state.read(cx).bounds.select_panel.clone(),
            ),
        ));
    }
    button
}

struct TabDragGhost {
    name: String,
}

impl Render for TabDragGhost {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .h(px(26.0))
            .px(px(10.0))
            .flex()
            .items_center()
            .rounded(px(4.0))
            .bg(color::BG)
            .border_1()
            .border_color(color::BORDER)
            .shadow(vec![ui::outset_ring(color::ACCENT.opacity(0.6))])
            .text_size(px(TAB_TEXT))
            .text_color(color::TEXT)
            .child(self.name.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::tab_at_point;
    use gpui_kit::{Bounds, point, px, size};

    fn rect(x: f32, y: f32, w: f32, h: f32) -> Bounds<gpui_kit::Pixels> {
        Bounds::new(point(px(x), px(y)), size(px(w), px(h)))
    }

    #[test]
    fn tab_at_point_clips_scrolled_out_tabs_to_strip_viewport() {
        let strip = Some(rect(52.0, 46.0, 200.0, 38.0));
        let tabs = vec![
            ("scrolled-left".to_string(), rect(-40.0, 46.0, 80.0, 38.0)),
            ("visible-a".to_string(), rect(52.0, 46.0, 100.0, 38.0)),
            ("partial-b".to_string(), rect(152.0, 46.0, 150.0, 38.0)),
            ("scrolled-right".to_string(), rect(302.0, 46.0, 100.0, 38.0)),
        ];

        assert_eq!(
            tab_at_point(point(px(10.0), px(60.0)), strip, &tabs),
            None,
            "scrolled-out tab to the left of the strip must not hit-test"
        );
        assert_eq!(
            tab_at_point(point(px(340.0), px(60.0)), strip, &tabs),
            None,
            "scrolled-out tab to the right of the strip must not hit-test"
        );
        assert_eq!(
            tab_at_point(point(px(100.0), px(60.0)), strip, &tabs).as_deref(),
            Some("visible-a"),
            "fully visible tab inside the strip hits"
        );
        assert_eq!(
            tab_at_point(point(px(200.0), px(60.0)), strip, &tabs).as_deref(),
            Some("partial-b"),
            "visible portion of a partially clipped tab hits"
        );
        assert_eq!(
            tab_at_point(point(px(260.0), px(60.0)), strip, &tabs),
            None,
            "clipped portion of a partially visible tab outside strip bounds must not hit"
        );
        assert_eq!(
            tab_at_point(point(px(100.0), px(60.0)), None, &tabs),
            None,
            "missing strip bounds never hit"
        );
    }
}
