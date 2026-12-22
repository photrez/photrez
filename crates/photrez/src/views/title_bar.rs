use std::sync::{Arc, OnceLock};

use gpui_kit::base::h_flex;
use gpui_kit::component::Icon;
// `.hover()` requires `StyledExt` on the identified `Stateful<Div>`.
use gpui_kit::base::StyledExt;
use gpui_kit::prelude::*;
use gpui_kit::{
    ClickEvent, Entity, FontWeight, ImageSource, MouseButton, RenderImage, SvgRenderer,
    TestSupportExt, Window, WindowControlArea, div, img, px,
};

use crate::components::ui;
use crate::i18n::t;
use crate::icons;
use crate::state::{AppState, MenuId};
use crate::tokens::{color, title};

const MENUS: &[&str] = &[
    "menus.file",
    "menus.edit",
    "menus.image",
    "menus.layer",
    "menus.view",
    "menus.window",
    "menus.help",
    "menus.settings",
];

static LOGO_IMAGE: OnceLock<Arc<RenderImage>> = OnceLock::new();

/// Rasterize the 30px mark at 2x (60px) before the first frame; failure is fatal.
#[expect(
    clippy::panic,
    reason = "logo raster failure is startup-fatal; a silently missing logo is a defect"
)]
pub fn init(svg: &SvgRenderer) {
    let image = svg
        .render_single_frame(icons::LOGO, 1.0)
        .unwrap_or_else(|e| {
            panic!(
                "the Photrez logo SVG failed to rasterise: {e}\n\
                 gradient/mask/filter support is the likely culprit"
            )
        });
    let _ = LOGO_IMAGE.set(image);
}

/// Render the 46px bar with platform-specific window controls.
/// AppKit uses traffic lights; Windows uses hit regions; Linux queries client decorations.
pub fn render(
    window: &mut Window,
    state: &Entity<AppState>,
    can_undo: bool,
    can_redo: bool,
    cx: &Context<crate::app::App>,
) -> impl IntoElement {
    h_flex()
        .relative()
        .h(px(title::HEADER_H))
        .flex_shrink_0()
        .items_center()
        .border_b_1()
        // The global #333333 border token overrides the #2e2e2e divider token.
        .border_color(color::BORDER)
        .bg(color::TOPBAR)
        .overflow_hidden()
        // Use Inter because GPUI's `.SystemUIFont` is Segoe UI here and changes menu widths.
        .font_family(ui::FONT_UI)
        .child(left_group(state, cx))
        .child(center_group(state, cx))
        .child(right_group(window, state, can_undo, can_redo, cx))
}

fn left_group(state: &Entity<AppState>, cx: &Context<crate::app::App>) -> impl IntoElement {
    h_flex()
        .min_w(px(0.))
        .items_center()
        .gap(px(title::LEFT_GAP))
        .self_stretch()
        .child(logo_cell())
        .child(menu_bar(state, cx))
}

fn logo_cell() -> impl IntoElement {
    // Traffic lights occupy the top-left on macOS; the reserved clearance is estimated.
    let pad_left = if cfg!(target_os = "macos") {
        title::LOGO_PAD_L_MACOS
    } else {
        title::LOGO_PAD_L
    };

    h_flex()
        .self_stretch()
        .flex_shrink_0()
        .items_center()
        .pl(px(pad_left))
        .pr(px(title::LOGO_PAD_R))
        .child(logo(title::LOGO))
}

/// Return the 512px artwork raster so the logo keeps its gradients, mask, and shadow.
#[expect(clippy::expect_used)] // init() is the parent's wiring responsibility; a missing raster is a programmer error, not a runtime one
pub(crate) fn logo(size: f32) -> impl IntoElement {
    let image = LOGO_IMAGE
        .get()
        .expect("title_bar::init() must run before the window opens");

    img(ImageSource::Render(image.clone()))
        .size(px(size))
        .flex_shrink_0()
}

/// No narrow-window menu variant is mounted; the baseline is 1366px wide.
/// Ink starts 10px inside each trigger. GPUI lacks letter spacing; 0.3px tracking leaves a 6.2px deficit over 32 glyphs.
/// Measured drift is 0.194px/glyph; the shaper adds 0.106px/glyph against 0.3px tracking.
/// Menu       Reference  Native  Delta  Glyphs
/// File          58.00      58    0.00       4
/// Edit          99.88      99   -0.88       4
/// Image        144.00     142   -2.00       5
/// Layer        201.47     198   -3.47       5
/// View         253.94     249   -4.94       4
/// Window       303.44     298   -5.44       6
/// Help         372.44     367   -5.44       4
/// Settings     421.20     415   -6.20       -
fn menu_bar(state: &Entity<AppState>, cx: &Context<crate::app::App>) -> impl IntoElement {
    h_flex()
        .self_stretch()
        .items_center()
        .gap(px(title::MENU_GAP))
        .children(
            MENUS
                .iter()
                .copied()
                .map(|key| menu_trigger(key, state, cx)),
        )
}

/// The catalog key sets a locale-independent id and localized label.
/// Click toggles a popup; hover switches between open menus.
fn menu_trigger(
    key: &'static str,
    state: &Entity<AppState>,
    cx: &Context<crate::app::App>,
) -> impl IntoElement {
    let menu = menu_id(key);
    let is_open = menu.is_some_and(|menu| state.read(cx).open_menu == Some(menu));
    let state_for_click = state.clone();
    let on_click = cx.listener(move |_, _, _, cx: &mut Context<crate::app::App>| {
        let Some(menu) = menu else {
            return;
        };
        state_for_click.update(cx, |state, _| {
            state.open_menu = if state.open_menu == Some(menu) {
                None
            } else {
                Some(menu)
            };
        });
        cx.notify();
    });
    let state_for_hover = state.clone();
    let on_hover = cx.listener(
        move |_, hovered: &bool, _, cx: &mut Context<crate::app::App>| {
            if !*hovered {
                return;
            }
            let Some(menu) = menu else {
                return;
            };
            let changed = state_for_hover.update(cx, |state, _| {
                if state.open_menu.is_some() && state.open_menu != Some(menu) {
                    state.open_menu = Some(menu);
                    true
                } else {
                    false
                }
            });
            if changed {
                cx.notify();
            }
        },
    );
    let measure = menu.map(|menu| state.read(cx).bounds.menu_trigger[menu.index()].clone());
    let mut trigger = div()
        .id(key)
        .test_support()
        .on_click(on_click)
        .on_hover(on_hover)
        .h_flex()
        .h(px(title::MENU_H))
        .items_center()
        .justify_center()
        .rounded(px(title::RADIUS))
        .px(px(pad_x(key)))
        .text_size(px(title::MENU_TEXT))
        .font_weight(FontWeight(500.))
        .text_color(color::TEXT_90)
        .hover(|s| s.bg(color::WHITE_45).text_color(color::TEXT))
        .active(|s| s.bg(color::WHITE_45).text_color(color::TEXT));
    if is_open {
        trigger = trigger.bg(color::WHITE_45).text_color(color::TEXT);
    }
    let mut wrapper = h_flex().relative().self_stretch().items_center();
    if let Some(measured) = measure {
        wrapper = wrapper.on_children_prepainted(move |children, _, _| {
            if let Some(bounds) = children.first() {
                measured.set(Some(*bounds));
            }
        });
    }
    wrapper.child(trigger.child(t(key)))
}

fn menu_id(key: &str) -> Option<MenuId> {
    match key {
        "menus.file" => Some(MenuId::File),
        "menus.edit" => Some(MenuId::Edit),
        "menus.image" => Some(MenuId::Image),
        "menus.layer" => Some(MenuId::Layer),
        "menus.view" => Some(MenuId::View),
        "menus.window" => Some(MenuId::Window),
        "menus.help" => Some(MenuId::Help),
        "menus.settings" => Some(MenuId::Settings),
        _ => None,
    }
}

/// Keep 10px padding; 10.6px rounds to 11px and adds ~0.8px per trigger.
fn pad_x(_label: &str) -> f32 {
    title::MENU_PX
}

/// The empty titlebar span: window drag region plus double-click zoom.
fn center_group(state: &Entity<AppState>, cx: &Context<crate::app::App>) -> impl IntoElement {
    let (has_document, document_name) = {
        let s = state.read(cx);
        (s.has_document, s.document_name.clone())
    };
    let named_document = has_document && !document_name.is_empty();
    h_flex()
        .id("titlebar-drag")
        .test_support()
        .min_w(px(title::CENTER_MIN_W))
        .flex_1()
        .items_center()
        .justify_center()
        .self_stretch()
        .when(cfg!(target_os = "windows"), |el| {
            el.window_control_area(WindowControlArea::Drag)
        })
        .when(cfg!(not(target_os = "windows")), |el| {
            // Windows maximises a caption double-click in its hit test.
            el.on_mouse_down(
                MouseButton::Left,
                |event: &gpui_kit::MouseDownEvent, window, _| match titlebar_press(
                    event.click_count,
                ) {
                    TitlebarPress::Zoom => window.zoom_window(),
                    TitlebarPress::Move => window.start_window_move(),
                },
            )
        })
        .child(
            h_flex()
                .items_center()
                .gap(px(title::CENTER_GAP))
                .opacity(0.9)
                .when(named_document, |el| {
                    el.child(
                        div()
                            .id("titlebar-document-name")
                            .test_support()
                            .text_size(px(title::MENU_TEXT))
                            .font_weight(FontWeight(600.))
                            .text_color(color::TEXT)
                            // Centered tracking shifts this row by 0.15px.
                            .child(document_name),
                    )
                    .child(
                        div()
                            .text_size(px(title::SEP_TEXT))
                            .text_color(color::TEXT_DIM_60)
                            .child("\u{b7}"), // i18n-exempt: glyph or symbol
                    )
                })
                .child(
                    div()
                        .text_size(px(title::WORDMARK_TEXT))
                        .font_weight(FontWeight(500.))
                        // Dim text at 80% measures ~3.2:1 contrast on the topbar.
                        .text_color(color::TEXT_DIM)
                        .child("photrez"), // i18n-exempt: product name
                ),
        )
}

/// The side-panel toggle appears below 1024px and is hidden at the 1366px baseline.
fn right_group(
    window: &mut Window,
    state: &Entity<AppState>,
    can_undo: bool,
    can_redo: bool,
    cx: &Context<crate::app::App>,
) -> impl IntoElement {
    let dock_open = state.read(cx).dock_open;
    h_flex()
        .min_w(px(0.))
        .items_center()
        .child(undo_group(dock_open, can_undo, can_redo, window, state, cx))
        .child(window_controls(window, cx.weak_entity()))
}

/// At 1366px, the 81px group places undo at x=1153, matching `manifest.json`.
fn undo_group(
    dock_open: bool,
    can_undo: bool,
    can_redo: bool,
    window: &Window,
    state: &Entity<AppState>,
    cx: &Context<crate::app::App>,
) -> impl IntoElement {
    // A live text draft owns the buttons, so their availability follows its stacks.
    let (can_undo, can_redo) = match state.read(cx).text_edit.as_ref() {
        Some(session) => (
            !session.undo_stack.is_empty(),
            !session.redo_stack.is_empty(),
        ),
        None => (can_undo, can_redo),
    };
    h_flex()
        .mr(px(title::UNDO_MR))
        .items_center()
        .gap(px(title::UNDO_GAP))
        .overflow_hidden()
        .text_color(color::ICON)
        .child(icon_button("undo", icons::UNDO, can_undo, cx, |app, cx| {
            app.history_shortcut(false, cx);
        }))
        .child(icon_button("redo", icons::REDO, can_redo, cx, |app, cx| {
            app.history_shortcut(true, cx);
        }))
        .child(rule())
        .when(window.bounds().size.width < px(1024.0), |row| {
            row.child(panel_toggle(dock_open, state, cx))
        })
}

fn panel_toggle(
    dock_open: bool,
    state: &Entity<AppState>,
    cx: &Context<crate::app::App>,
) -> impl IntoElement {
    let state = state.clone();
    div()
        .id("panel-toggle")
        .test_support()
        .h_flex()
        .size(px(title::UNDO_BTN))
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .rounded(px(title::RADIUS))
        .hover(|s| s.bg(color::WHITE_45).text_color(color::TEXT))
        .on_click(cx.listener(move |_app, _event, _window, cx| {
            state.update(cx, |state, _| state.dock_open = !state.dock_open);
            cx.notify();
        }))
        .child(
            Icon::default()
                .data(if dock_open {
                    icons::PANEL_RIGHT_CLOSE
                } else {
                    icons::PANEL_RIGHT_OPEN
                })
                .size(px(title::ICON_16))
                .text_color(color::ICON),
        )
}

type TitleAction = fn(&mut crate::app::App, &mut Context<crate::app::App>);

/// What a press on the titlebar drag region does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TitlebarPress {
    Move,
    Zoom,
}

fn titlebar_press(click_count: usize) -> TitlebarPress {
    if click_count >= 2 {
        TitlebarPress::Zoom
    } else {
        TitlebarPress::Move
    }
}

/// A titlebar icon button; a disabled one dims and stays inert.
fn icon_button(
    id: &'static str,
    icon: &'static [u8],
    enabled: bool,
    cx: &Context<crate::app::App>,
    action: TitleAction,
) -> impl IntoElement {
    let mut button = div()
        .id(id)
        .test_support()
        .h_flex()
        .size(px(title::UNDO_BTN))
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .rounded(px(title::RADIUS))
        .child(
            Icon::default()
                .data(icon)
                .size(px(title::ICON_16))
                // Icon tint resolves before hover styles, so hover changes only the button background.
                .text_color(color::ICON),
        );
    if enabled {
        button = button
            .hover(|s| s.bg(color::WHITE_45).text_color(color::TEXT))
            .on_click(cx.listener(move |app, _: &ClickEvent, _window, cx| action(app, cx)));
    } else {
        button = button.opacity(0.4);
    }
    button
}

fn rule() -> impl IntoElement {
    div()
        .mx(px(title::RULE_MX))
        .h(px(title::RULE_H))
        .w(px(1.))
        .bg(color::DIVIDER)
}

mod window_controls;
use window_controls::window_controls;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pad_x_returns_menu_px_for_any_label() {
        assert_eq!(pad_x("File"), title::MENU_PX);
        assert_eq!(pad_x("Settings"), title::MENU_PX);
        assert_eq!(pad_x(""), title::MENU_PX);
    }

    #[test]
    fn a_titlebar_press_zooms_on_double_click_and_moves_otherwise() {
        assert_eq!(titlebar_press(1), TitlebarPress::Move);
        assert_eq!(titlebar_press(2), TitlebarPress::Zoom);
        assert_eq!(titlebar_press(3), TitlebarPress::Zoom);
    }

    #[test]
    fn menus_array_is_the_pinned_order() {
        assert_eq!(
            MENUS,
            &[
                "menus.file",
                "menus.edit",
                "menus.image",
                "menus.layer",
                "menus.view",
                "menus.window",
                "menus.help",
                "menus.settings",
            ]
        );
        assert_eq!(t(MENUS[0]), "File");
        assert_eq!(t(MENUS[7]), "Settings");
    }
}
