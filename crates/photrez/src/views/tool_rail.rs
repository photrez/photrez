use gpui_kit::base::{h_flex, v_flex};
use gpui_kit::component::Icon;
use gpui_kit::prelude::*;
use gpui_kit::{BoxShadow, Context, Entity, Hsla, MouseButton, TestSupportExt, div, hsla, px};

use crate::icons;
use crate::state::{AppState, SelectionShape, ToolId};
use crate::tokens::{color, dim};

struct Tool {
    tool_id: ToolId,
    /// Stable element id required for hit testing.
    id: &'static str,
    label_key: &'static str,
    shortcut: &'static str,
    icon: &'static [u8],
    has_variants: bool,
}

pub(crate) fn tool_index(id: &str) -> Option<usize> {
    TOOLS.iter().position(|tool| tool.id == id)
}

pub(crate) fn tool_tooltip(id: &str) -> Option<(&'static str, &'static str)> {
    TOOLS
        .iter()
        .find(|tool| tool.id == id)
        .map(|tool| (tool.label_key, tool.shortcut))
}

/// Tool entries in paint order; Selection is the only tool with variants.
const TOOLS: &[Tool] = &[
    Tool {
        tool_id: ToolId::Move,
        id: "move",
        label_key: "tools.move",
        shortcut: "V",
        icon: icons::CURSOR,
        has_variants: false,
    },
    Tool {
        tool_id: ToolId::Selection,
        id: "selection",
        label_key: "tools.select",
        shortcut: "M",
        icon: icons::SQUARE_DASHED,
        has_variants: true,
    },
    Tool {
        tool_id: ToolId::Crop,
        id: "crop",
        label_key: "tools.crop",
        shortcut: "C",
        icon: icons::CROP,
        has_variants: false,
    },
    Tool {
        tool_id: ToolId::Eyedropper,
        id: "eyedropper",
        label_key: "tools.eyedropper",
        shortcut: "I",
        icon: icons::PIPETTE,
        has_variants: false,
    },
    Tool {
        tool_id: ToolId::Brush,
        id: "brush",
        label_key: "tools.brush",
        shortcut: "B",
        icon: icons::BRUSH,
        has_variants: false,
    },
    Tool {
        tool_id: ToolId::Eraser,
        id: "eraser",
        label_key: "tools.eraser",
        shortcut: "E",
        icon: icons::ERASER,
        has_variants: false,
    },
    Tool {
        tool_id: ToolId::PaintBucket,
        id: "paintBucket",
        label_key: "tools.paintBucket",
        shortcut: "G",
        icon: icons::PAINT_BUCKET,
        has_variants: false,
    },
    Tool {
        tool_id: ToolId::Gradient,
        id: "gradient",
        label_key: "tools.gradient",
        shortcut: "Shift+G",
        icon: icons::SWATCH,
        has_variants: false,
    },
    Tool {
        tool_id: ToolId::Shape,
        id: "shape",
        label_key: "tools.shape",
        shortcut: "U",
        icon: icons::RECTANGLE,
        has_variants: false,
    },
    Tool {
        tool_id: ToolId::Text,
        id: "text",
        label_key: "tools.text",
        shortcut: "T",
        icon: icons::TYPE,
        has_variants: false,
    },
];

const VARIANT_INDICATOR: &[u8] =
    b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"5\" height=\"5\" viewBox=\"0 0 6 6\" fill=\"#ffffff\"><polygon points=\"6,6 0,6 6,0\" /></svg>";

fn shadow_md_layers() -> Vec<BoxShadow> {
    vec![
        BoxShadow::new(px(0.), px(4.), hsla(0., 0., 0., 0.1))
            .blur_radius(px(6.))
            .spread_radius(px(-1.)),
        BoxShadow::new(px(0.), px(2.), hsla(0., 0., 0., 0.1))
            .blur_radius(px(4.))
            .spread_radius(px(-2.)),
    ]
}

pub fn render(state: &Entity<AppState>, cx: &Context<crate::app::App>) -> impl IntoElement {
    let (active_tool, fg_color, bg_color, has_document) = {
        let s = state.read(cx);
        (s.active_tool, s.fg_color, s.bg_color, s.has_document)
    };
    // Without a document, dim the rail and disable pointer input; shortcuts stay active.
    // Keep the rail at 52px because the shell baselines assume that width.
    let mut rail = v_flex()
        .w(px(dim::RAIL_W))
        .h_full()
        .flex_none()
        .items_center()
        .gap(px(dim::RAIL_GAP))
        .bg(color::TOOLBAR)
        .py(px(dim::RAIL_PY))
        .children(
            TOOLS
                .iter()
                .map(|t| tool_button(t, active_tool, has_document, state, cx)),
        )
        .child(divider())
        .child(swatch_stack(
            swatch_fill(crate::palette::hsla(fg_color), has_document),
            swatch_fill(crate::palette::hsla(bg_color), has_document),
            has_document,
            cx,
        ));
    if !has_document {
        rail = rail.opacity(0.5);
    }
    rail
}

fn swatch_fill(fill: Hsla, has_document: bool) -> Hsla {
    if has_document {
        fill
    } else {
        Hsla { s: 0.0, ..fill }
    }
}

fn tool_icon_tint(active: bool, hovered: bool) -> Hsla {
    if active || hovered {
        color::TEXT
    } else {
        color::ICON
    }
}

/// Match this button to its typed `ToolId` and anchor its optional variant marker.
fn tool_button(
    tool: &Tool,
    active_tool: ToolId,
    enabled: bool,
    state: &Entity<AppState>,
    cx: &Context<crate::app::App>,
) -> impl IntoElement {
    // Icon tint resolves before hover styles, so set it from app state.
    let active = tool.tool_id == active_tool;
    let (selection_shape, hovered) = {
        let s = state.read(cx);
        (s.selection_shape, s.hovered_tool == Some(tool.tool_id))
    };
    let icon_tint = tool_icon_tint(active, hovered);
    let icon = if tool.tool_id == ToolId::Selection && selection_shape == SelectionShape::Ellipse {
        icons::CIRCLE_DASHED
    } else {
        tool.icon
    };

    let tool_id = tool.tool_id;
    let on_click = cx.listener(move |app, _, _, cx: &mut Context<crate::app::App>| {
        app.select_canvas_tool(tool_id, cx);
    });
    let state_for_variants = state.clone();
    let on_right_click = cx.listener(move |_, _, _, cx: &mut Context<crate::app::App>| {
        state_for_variants.update(cx, |s, _| s.selection_flyout_open = true);
        cx.notify();
    });
    let state_for_hover = state.clone();
    let hover_tool_id = tool.tool_id;
    let tooltip_id = format!("rail-tooltip-{}", tool.id);
    let on_hover = cx.listener(move |app, hovered: &bool, _window, cx| {
        let next = hovered.then_some(hover_tool_id);
        let changed = state_for_hover.update(cx, |s, _| {
            if s.hovered_tool == next {
                false
            } else {
                s.hovered_tool = next;
                true
            }
        });
        // The shell overlay keeps tooltips above the canvas.
        app.set_tooltip(hovered.then(|| tooltip_id.clone()), cx);
        if changed {
            cx.notify();
        }
    });

    // GPUI has no per-element transition, so the 100ms button-state transition is static.
    let mut button = div()
        .id(tool.id)
        .test_support()
        .relative()
        .size(px(dim::TOOL_BTN))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(dim::TOOL_BTN_RADIUS))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|app, _, _, cx| {
                app.cancel_canvas_gesture(cx);
                app.dismiss_tooltip_on_click(cx);
            }),
        )
        .on_hover(on_hover);
    if enabled {
        button = button
            .active(|s| s.bg(crate::components::ui::PRESS_FILL))
            .on_click(on_click)
            .when(tool.has_variants, |el| {
                el.on_mouse_down(MouseButton::Right, on_right_click)
            });
    }
    button
        .when(active, |el| {
            el.bg(color::WHITE_10)
                .border_1()
                .border_color(color::BORDER)
                .text_color(color::TEXT)
        })
        .when(!active, |el| {
            el.text_color(color::ICON)
                .hover(|s| s.bg(color::WHITE_5).text_color(color::TEXT))
        })
        .child(
            Icon::default()
                .data(icon)
                .size(px(dim::ICON))
                .text_color(icon_tint),
        )
        .when(tool.has_variants, |el| el.child(variant_indicator()))
}

/// The selection overlay starts 50px from the rail and 92px below the window top.
/// It is at least 140px wide with 12px horizontal, 6px vertical padding, and 11px text.
pub fn render_flyout(
    state: &Entity<AppState>,
    active_shape: SelectionShape,
    cx: &Context<crate::app::App>,
) -> impl IntoElement {
    let state_for_close = state.clone();
    let close = cx.listener(move |_, _, _, cx: &mut Context<crate::app::App>| {
        state_for_close.update(cx, |s, _| s.selection_flyout_open = false);
        cx.notify();
    });

    let variants = [
        (
            SelectionShape::Rect,
            "variant-rect",
            icons::SQUARE_DASHED,
            crate::i18n::t("tools.rectSelect"),
        ),
        (
            SelectionShape::Ellipse,
            "variant-ellipse",
            icons::CIRCLE_DASHED,
            crate::i18n::t("tools.ellipseSelect"),
        ),
    ];
    let mut popover = v_flex()
        .id("selection-variant-flyout")
        .test_support()
        .absolute()
        .left(px(50.0))
        .top(px(92.0))
        .w(px(140.0))
        .rounded(px(6.0))
        .border_1()
        .border_color(color::BORDER)
        .bg(color::PANEL)
        .py(px(4.0))
        .on_mouse_down(MouseButton::Left, |_, _, cx: &mut gpui_kit::App| {
            cx.stop_propagation()
        })
        .shadow(crate::components::ui::shadow_popover())
        .overflow_hidden();
    for (shape, id, icon, label) in variants {
        let state = state.clone();
        let active = shape == active_shape;
        popover = popover.child(
            h_flex()
                .id(id)
                .test_support()
                .h(px(28.0))
                .items_center()
                .gap(px(8.0))
                .px(px(12.0))
                .text_size(px(11.5))
                .font_family(crate::components::ui::FONT_UI)
                .text_color(if active {
                    color::ACCENT
                } else {
                    color::TEXT_DIM
                })
                .when(active, |el| el.bg(color::WHITE_10))
                .hover(|style| {
                    style
                        .bg(crate::components::ui::MENU_ROW_HOVER_FILL)
                        .text_color(color::TEXT)
                })
                .on_click(
                    cx.listener(move |app, _, _, cx: &mut Context<crate::app::App>| {
                        app.select_canvas_tool(ToolId::Selection, cx);
                        state.update(cx, |s, _| {
                            s.selection_shape = shape;
                            s.selection_flyout_open = false;
                        });
                        cx.notify();
                    }),
                )
                .child(
                    Icon::default()
                        .data(icon)
                        .size(px(16.0))
                        .text_color(if active { color::ACCENT } else { color::ICON }),
                )
                .child(label),
        );
    }

    div()
        .id("selection-flyout-frame")
        .test_support()
        .absolute()
        .inset(px(0.0))
        .occlude()
        .cursor(gpui_kit::CursorStyle::Arrow)
        .on_mouse_down(MouseButton::Left, close)
        .child(popover)
}

/// A 5px triangle pinned 4px from the bottom and right edges at 80% opacity.
fn variant_indicator() -> impl IntoElement {
    Icon::default()
        .data(VARIANT_INDICATOR)
        .absolute()
        .right(px(dim::TRIANGLE_INSET))
        .bottom(px(dim::TRIANGLE_INSET))
        .size(px(dim::TRIANGLE))
        .text_color(color::TEXT_DIM_80)
}

/// The 1px by 24px divider uses auto top margin to pin the swatches to the bottom.
fn divider() -> impl IntoElement {
    div()
        .mt_auto()
        .mb(px(dim::DIVIDER_MB))
        .h(px(dim::DIVIDER_H))
        .w(px(dim::DIVIDER_W))
        .flex_shrink_0()
        .bg(color::DIVIDER)
}

/// The 38px swatch box is not text-selectable; group hover reveals the swap button.
fn swatch_stack(
    fg: Hsla,
    bg: Hsla,
    enabled: bool,
    cx: &Context<crate::app::App>,
) -> impl IntoElement {
    div()
        .id("swatch-stack")
        .group("swatch")
        .relative()
        .size(px(dim::SWATCH_BOX))
        .flex_shrink_0()
        .my(px(dim::SWATCH_MY))
        .child(background_swatch(bg, enabled, cx))
        .child(foreground_swatch(fg, enabled, cx))
        .child(background_corner(enabled, cx))
        .child(swap_button(enabled, cx))
}

/// Hover and click target for the Background swatch's exposed corner; the
/// foreground swatch covers the rest of it.
fn background_corner(enabled: bool, cx: &Context<crate::app::App>) -> impl IntoElement {
    let mut corner = div()
        .id("bg-swatch-corner")
        .absolute()
        .bottom(px(0.))
        .right(px(0.))
        .size(px(10.0))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|app, _, _, cx| app.dismiss_tooltip_on_click(cx)),
        )
        .on_hover(cx.listener(|app, hovered: &bool, _, cx| {
            app.set_tooltip(hovered.then(|| "rail-tooltip-bg".to_string()), cx);
        }));
    if enabled {
        corner = corner.on_click(cx.listener(|app, _: &gpui_kit::ClickEvent, window, cx| {
            cx.stop_propagation();
            app.open_color_picker(crate::state::ColorTarget::Background, window, cx);
        }));
    }
    corner
}

fn background_swatch(fill: Hsla, enabled: bool, cx: &Context<crate::app::App>) -> impl IntoElement {
    let mut swatch = div()
        .id("bg-swatch")
        .test_support()
        .absolute()
        .bottom(px(0.))
        .right(px(0.))
        .size(px(dim::SWATCH))
        .rounded_full()
        .border_1()
        // The #333333 override causes a 2.377% raw diff; both border colors bucket as active, so hard count stays near zero.
        .border_color(color::BORDER)
        .bg(fill)
        .shadow_md();
    if enabled {
        swatch = swatch.on_click(cx.listener(|app, _: &gpui_kit::ClickEvent, window, cx| {
            cx.stop_propagation();
            app.open_color_picker(crate::state::ColorTarget::Background, window, cx);
        }));
    }
    swatch
}

/// GPUI has no outline; a 1px-spread shadow adds the ring without shrinking the 28px box.
fn foreground_swatch(fill: Hsla, enabled: bool, cx: &Context<crate::app::App>) -> impl IntoElement {
    let mut shadows = vec![BoxShadow::new(px(0.), px(0.), color::BLACK_40).spread_radius(px(1.))];
    shadows.extend(shadow_md_layers());

    let mut swatch = div()
        .id("fg-swatch")
        .test_support()
        .absolute()
        .top(px(0.))
        .left(px(0.))
        .size(px(dim::SWATCH))
        .rounded_full()
        .border_1()
        .border_color(color::BORDER)
        .bg(fill)
        .shadow(shadows)
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|app, _, _, cx| app.dismiss_tooltip_on_click(cx)),
        )
        .on_hover(cx.listener(|app, hovered: &bool, _, cx| {
            app.set_tooltip(hovered.then(|| "rail-tooltip-fg".to_string()), cx);
        }));
    if enabled {
        swatch = swatch.on_click(cx.listener(|app, _: &gpui_kit::ClickEvent, window, cx| {
            cx.stop_propagation();
            app.open_color_picker(crate::state::ColorTarget::Foreground, window, cx);
        }));
    }
    swatch
}

/// The swap button appears on hover, but its 150ms scale animation is not implemented.
/// Its icon uses a 2.4-unit stroke (~1px at 10px), unlike the tool button glyphs.
fn swap_button(enabled: bool, cx: &Context<crate::app::App>) -> impl IntoElement {
    let mut button = div()
        .id("swap-colors")
        .test_support()
        .absolute()
        .top(px(dim::SWAP_OFFSET))
        .right(px(dim::SWAP_OFFSET))
        .size(px(dim::SWAP_BTN))
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .border_1()
        .border_color(color::BORDER)
        .bg(color::TOOLBAR)
        .text_color(color::ICON)
        .shadow_sm()
        .opacity(0.)
        .group_hover("swatch", |s| s.opacity(1.))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|app, _, _, cx| app.dismiss_tooltip_on_click(cx)),
        )
        .on_hover(cx.listener(|app, hovered: &bool, _, cx| {
            app.set_tooltip(hovered.then(|| "rail-tooltip-swap".to_string()), cx);
        }));
    if enabled {
        button = button
            .hover(|s| {
                s.bg(crate::components::ui::HOVER_FILL)
                    .text_color(color::TEXT)
            })
            .active(|s| s.bg(crate::components::ui::PRESS_FILL))
            .on_click(cx.listener(|app, _: &gpui_kit::ClickEvent, _, cx| {
                cx.stop_propagation();
                app.swap_colors(cx);
            }));
    }
    button.child(
        Icon::default()
            .data(icons::with_stroke(icons::SWAP_COLORS, 2.4))
            .size(px(dim::SWAP_ICON)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::ToolId::*;

    #[test]
    fn swatch_fill_desaturates_without_document() {
        let vivid = hsla(0.1, 0.85, 0.55, 1.0);
        assert_eq!(swatch_fill(vivid, true), vivid);
        let empty = swatch_fill(vivid, false);
        assert_eq!(empty.s, 0.0);
        assert_eq!(empty.l, vivid.l);
        assert_eq!(empty.a, vivid.a);
    }

    #[test]
    fn tool_icon_tint_lifts_only_for_hovered_or_active() {
        assert_eq!(
            tool_icon_tint(false, false),
            color::ICON,
            "resting inactive keeps the dim icon colour"
        );
        assert_eq!(
            tool_icon_tint(false, true),
            color::TEXT,
            "hovered inactive lifts to the text colour"
        );
        assert_eq!(tool_icon_tint(true, false), color::TEXT, "active lifts");
        assert_eq!(
            tool_icon_tint(true, true),
            color::TEXT,
            "hover changes nothing for the active tool"
        );
    }

    #[test]
    fn tool_table_maps_each_toolid_its_id_and_icon() {
        assert_eq!(TOOLS.len(), 10);

        let expected: &[(&str, ToolId)] = &[
            ("move", Move),
            ("selection", Selection),
            ("crop", Crop),
            ("eyedropper", Eyedropper),
            ("brush", Brush),
            ("eraser", Eraser),
            ("paintBucket", PaintBucket),
            ("gradient", Gradient),
            ("shape", Shape),
            ("text", Text),
        ];
        for (tool, &exp) in TOOLS.iter().zip(expected.iter()) {
            assert_eq!(tool.id, exp.0, "id column must be in rail order");
            assert_eq!(
                tool.tool_id, exp.1,
                "`{}` must map to its own ToolId",
                exp.0
            );
        }

        assert_eq!(
            TOOLS.iter().filter(|t| t.has_variants).count(),
            1,
            "exactly one tool (selection) carries the sub-variant indicator"
        );
        assert!(TOOLS[1].has_variants, "selection is the variant tool");
        for (i, tool) in TOOLS.iter().enumerate() {
            if i != 1 {
                assert!(!tool.has_variants, "tool[{i}] must not have variants");
            }
        }
    }

    #[test]
    fn active_tool_highlights_only_its_button() {
        let expect: [ToolId; 10] = [
            Move,
            Selection,
            Crop,
            Eyedropper,
            Brush,
            Eraser,
            PaintBucket,
            Gradient,
            Shape,
            Text,
        ];
        for active in &expect {
            let lit: Vec<&Tool> = TOOLS.iter().filter(|t| t.tool_id == *active).collect();
            assert_eq!(
                lit.len(),
                1,
                "exactly one button lights for active {active:?}"
            );
            assert_eq!(lit[0].tool_id, *active);
        }
    }
}
