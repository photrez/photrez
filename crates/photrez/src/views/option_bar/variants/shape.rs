//! The Shape bar: kind options, their labels and indices, and the fill, stroke
//! and radius controls.
use rust_i18n::t;

use super::*;
use photrez_core::document::layer_params::{ShapeFillKind, ShapeGradientKind, ShapeParams};

const SHAPE_KIND_OPTION_KEYS: [&str; 11] = [
    "tools.options.shapes.rect",
    "tools.options.shapes.ellipse",
    "tools.options.shapes.line",
    "tools.options.shapes.arrow",
    "tools.options.shapes.triangle",
    "tools.options.shapes.star",
    "tools.options.shapes.blockArrow",
    "tools.options.shapes.heart",
    "tools.options.shapes.diamond",
    "tools.options.shapes.speechBubble",
    "tools.options.shapes.hexagon",
];

fn shape_kind_option_labels(locale: crate::i18n::Locale) -> &'static [&'static str; 11] {
    static CACHE: std::sync::OnceLock<
        std::sync::Mutex<std::collections::HashMap<&'static str, &'static [&'static str; 11]>>,
    > = std::sync::OnceLock::new();

    let map = CACHE.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()));
    let mut guard = map.lock().unwrap_or_else(|e| e.into_inner());
    guard.entry(locale.code()).or_insert_with(|| {
        Box::leak(Box::new(SHAPE_KIND_OPTION_KEYS.map(|key| {
            Box::leak(crate::i18n::t_in(locale, key).into_boxed_str()) as &'static str
        })))
    })
}

const FILL_MODE_OPTIONS: [&str; 3] = [
    "tools.options.fillSolid",
    "tools.options.fillGradient",
    "tools.options.fillNone",
];
const GRADIENT_TYPE_OPTION_KEYS: [&str; 2] = ["tools.options.linear", "tools.options.radial"];
const GRADIENT_PRESET_OPTION_KEYS: [&str; 2] =
    ["tools.options.fgBg", "tools.options.fgTransparent"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GradientPresetSelection {
    FgBg,
    FgTransparent,
    Custom,
}

fn translated_gradient_label(locale: crate::i18n::Locale, key: &str) -> &'static str {
    // live_select takes 'static labels; the per-locale cache bounds allocation to 4 strings/locale.
    Box::leak(crate::i18n::t_in(locale, key).into_boxed_str()) as &'static str
}

pub(super) fn gradient_option_labels(
    locale: crate::i18n::Locale,
) -> (&'static [&'static str; 2], &'static [&'static str; 2]) {
    type Entry = &'static ([&'static str; 2], [&'static str; 2]);
    static CACHE: std::sync::OnceLock<
        std::sync::Mutex<std::collections::HashMap<&'static str, Entry>>,
    > = std::sync::OnceLock::new();

    let map = CACHE.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()));
    let (types, presets) = {
        let mut guard = map.lock().unwrap_or_else(|e| e.into_inner());
        *guard.entry(locale.code()).or_insert_with(|| {
            Box::leak(Box::new((
                GRADIENT_TYPE_OPTION_KEYS.map(|key| translated_gradient_label(locale, key)),
                GRADIENT_PRESET_OPTION_KEYS.map(|key| translated_gradient_label(locale, key)),
            )))
        })
    };
    (types, presets)
}

/// The preset a selected shape's stored stops represent. The bar rebuilds a
/// preset from the drawing foreground/background, so classification must use
/// those colours, not the layer's stored solid `fill.color`.
fn selected_gradient_preset(
    selected: Option<&ShapeParams>,
    default_transparent: bool,
    fg: [u8; 4],
    bg: [u8; 4],
) -> GradientPresetSelection {
    let Some(params) = selected else {
        return if default_transparent {
            GradientPresetSelection::FgTransparent
        } else {
            GradientPresetSelection::FgBg
        };
    };
    if params.fill.kind != photrez_core::document::layer_params::ShapeFillKind::Gradient {
        return GradientPresetSelection::Custom;
    }
    let Some(gradient) = params.fill.gradient.as_ref() else {
        return GradientPresetSelection::Custom;
    };
    let [first, last] = gradient.stops.as_slice() else {
        return GradientPresetSelection::Custom;
    };
    if first.position != 0.0 || last.position != 1.0 {
        return GradientPresetSelection::Custom;
    }
    let (Some(first), Some(last)) = (
        preview_stop_color(&first.color),
        preview_stop_color(&last.color),
    ) else {
        return GradientPresetSelection::Custom;
    };
    let mut fade = fg;
    fade[3] = 0;
    // Reverse swaps the stops, so either order names the same preset.
    if (first == fg && last == fade) || (last == fg && first == fade) {
        GradientPresetSelection::FgTransparent
    } else if (first == fg && last == bg) || (last == fg && first == bg) {
        GradientPresetSelection::FgBg
    } else {
        GradientPresetSelection::Custom
    }
}

fn fill_mode_option_labels(locale: crate::i18n::Locale) -> &'static [&'static str] {
    static CACHE: std::sync::OnceLock<
        std::sync::Mutex<std::collections::HashMap<&'static str, &'static [&'static str; 3]>>,
    > = std::sync::OnceLock::new();

    // live_select requires static labels, so cache once per embedded locale.
    let map = CACHE.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()));
    let mut guard = map.lock().unwrap_or_else(|e| e.into_inner());
    *guard.entry(locale.code()).or_insert_with(|| {
        Box::leak(Box::new(FILL_MODE_OPTIONS.map(|key| {
            Box::leak(crate::i18n::t_in(locale, key).into_boxed_str()) as &'static str
        })))
    })
}

/// The type selector follows the selected shape's stored gradient kind. Only
/// a shape without a stored gradient uses the tool's radial flag.
fn selected_gradient_radial(params: Option<&ShapeParams>, default_radial: bool) -> bool {
    params.map_or(default_radial, |params| {
        params
            .fill
            .gradient
            .as_ref()
            .map_or(default_radial, |gradient| {
                gradient.kind == ShapeGradientKind::Radial
            })
    })
}

/// Preview-only colour parse. The transparent gradient preset stores an
/// 8-digit `#rrggbbaa` stop, which the shared swatch parser rejects by design.
fn preview_stop_color(text: &str) -> Option<[u8; 4]> {
    if let Some(color) = crate::palette::parse_hex(text) {
        return Some(color);
    }
    let digits = text.strip_prefix('#').unwrap_or(text);
    if digits.len() != 8 || !digits.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let channel = |index: usize| u8::from_str_radix(&digits[index..index + 2], 16).ok();
    Some([channel(0)?, channel(2)?, channel(4)?, channel(6)?])
}

/// Fallback strip colours match `shape_gradient_from_paint`: the transparent
/// preset is set first, then Reverse swaps the two ends. `gradient_preview`
/// follows the paint tool, where Reverse does not apply to that preset.
fn shape_preview_from_paint(
    fg: [u8; 4],
    bg: [u8; 4],
    fg_transparent: bool,
    reverse: bool,
) -> (Hsla, Hsla) {
    let mut from = fg;
    let mut to = if fg_transparent {
        let mut transparent = fg;
        transparent[3] = 0;
        transparent
    } else {
        bg
    };
    if reverse {
        std::mem::swap(&mut from, &mut to);
    }
    (crate::palette::hsla(from), crate::palette::hsla(to))
}

/// In edit mode the preview strip shows the selected shape's own stops. The
/// tool swatches are defaults and only paint the next shape drawn.
fn shape_preview_endpoints(
    selected: Option<&photrez_core::document::layer_params::ShapeParams>,
    fg: [u8; 4],
    bg: [u8; 4],
    fg_transparent: bool,
    reverse: bool,
) -> (Hsla, Hsla) {
    selected
        .filter(|params| {
            params.fill.kind == photrez_core::document::layer_params::ShapeFillKind::Gradient
        })
        .and_then(|params| params.fill.gradient.as_ref())
        .and_then(|gradient| {
            let first = gradient.stops.first()?;
            let last = gradient.stops.last()?;
            let from = preview_stop_color(&first.color)?;
            let to = preview_stop_color(&last.color)?;
            Some((crate::palette::hsla(from), crate::palette::hsla(to)))
        })
        .unwrap_or_else(|| shape_preview_from_paint(fg, bg, fg_transparent, reverse))
}

pub(super) fn shape_kind_index(kind: ShapeKind, arrow_head: bool) -> usize {
    match kind {
        ShapeKind::Rect => 0,
        ShapeKind::Ellipse => 1,
        ShapeKind::Line if arrow_head => 3,
        ShapeKind::Line => 2,
        ShapeKind::Triangle => 4,
        ShapeKind::Star => 5,
        ShapeKind::BlockArrow => 6,
        ShapeKind::Heart => 7,
        ShapeKind::Diamond => 8,
        ShapeKind::SpeechBubble => 9,
        ShapeKind::Hexagon => 10,
    }
}

/// The `Shape` variant: draw mode writes the next-shape
/// defaults, edit mode reads the selected shape layer's live parameters.
pub(super) fn shape_items(
    state: &gpui_kit::Entity<AppState>,
    row: Div,
    cx: &Context<crate::app::App>,
    more: &mut Option<Div>,
) -> Div {
    let (
        kind,
        open,
        cursor,
        fill_mode,
        fill_color,
        fg_color,
        bg_color,
        radial,
        fg_transparent,
        gradient_preset,
        reverse,
        stroke,
        stroke_width,
        stroke_color,
        stroke_open,
        stroke_editing,
        stroke_panel_bounds,
        radius,
        arrow,
        editing,
    ) = {
        let s = state.read(cx);
        let layer = s.selected_shape.as_ref();
        (
            layer.map_or(s.shape_kind, |params| params.kind),
            s.open_select,
            s.select_cursor,
            layer.map_or(s.shape_fill_mode, |params| params.fill.kind),
            layer
                .and_then(|params| crate::palette::parse_hex(&params.fill.color))
                .unwrap_or(s.fg_color),
            s.fg_color,
            s.bg_color,
            selected_gradient_radial(layer, s.gradient_radial),
            s.gradient_fg_transparent,
            selected_gradient_preset(layer, s.gradient_fg_transparent, s.fg_color, s.bg_color),
            s.gradient_reverse,
            s.effective_shape_stroke(),
            layer.map_or(s.shape_stroke_width, |params| params.stroke.width),
            layer
                .and_then(|params| crate::palette::parse_hex(&params.stroke.color))
                .unwrap_or(s.shape_stroke_color),
            s.stroke_popover_open,
            s.num_field
                .as_ref()
                .filter(|field| field.id == "opt-stroke-width")
                .map(|field| field.edit.clone()),
            s.bounds.stroke_panel.clone(),
            layer.map_or(s.shape_radius, |params| params.radius),
            layer.map_or(s.shape_arrow_head, |params| params.arrow_head),
            s.num_field
                .as_ref()
                .filter(|field| field.id == "opt-shape-radius")
                .map(|field| field.edit.clone()),
        )
    };
    let (gradient_from, gradient_to) = shape_preview_endpoints(
        state.read(cx).selected_shape.as_ref(),
        fg_color,
        bg_color,
        fg_transparent,
        reverse,
    );
    let gradient_preset_prefix = format!("{}: ", t!("tools.options.gradientPreset"));
    let (gradient_type_options, gradient_preset_options) =
        gradient_option_labels(crate::i18n::locale());
    let (gradient_preset_label, gradient_preset_index) = match gradient_preset {
        GradientPresetSelection::FgBg => (String::from(t!("tools.options.fgBg")), 0),
        GradientPresetSelection::FgTransparent => {
            (String::from(t!("tools.options.fgTransparent")), 1)
        }
        GradientPresetSelection::Custom => (String::from(t!("crop.custom")), 2),
    };
    let fill_view = ShapeFillView {
        mode: fill_mode,
        solid: fill_color,
        from: gradient_from,
        to: gradient_to,
        radial,
        preset_label: gradient_preset_label,
        preset_index: gradient_preset_index,
        preset_prefix: gradient_preset_prefix,
        type_options: gradient_type_options.as_slice(),
        preset_options: gradient_preset_options.as_slice(),
        cursor,
        open,
        reverse,
        fg_transparent,
    };
    let shape_kind_labels = shape_kind_option_labels(crate::i18n::locale());
    let active_shape_index = shape_kind_index(kind, arrow);
    let kind_icon = if kind == ShapeKind::Line && arrow {
        icons::SHAPE_ARROW
    } else {
        shape_kind_icon(kind)
    };
    let mut row = row
        .child(tool_pill(
            icons::with_stroke(kind_icon, STROKE_PILL),
            String::from(t!("tools.shape")),
        ))
        .child(divider())
        .child(tooltip(
            state,
            "opt-shape-kind",
            "Select shape", // i18n-exempt: not in catalog (accessibility label only)
            None,
            cx,
            live_select(
                "opt-shape-kind",
                Some(kind_icon),
                None,
                shape_kind_labels[active_shape_index].to_string(),
                shape_kind_labels.as_slice(),
                if open == Some("opt-shape-kind") {
                    cursor
                } else {
                    active_shape_index
                },
                open == Some("opt-shape-kind"),
                state.read(cx).bounds.select_panel.clone(),
                cx,
            ),
        ))
        .child(divider())
        .child(shape_fill_control(state, fill_view, cx))
        .child(divider())
        .child(tooltip(
            state,
            "opt-shape-stroke",
            String::from(t!("tools.options.strokeOptions")),
            None,
            cx,
            stroke_control(
                stroke,
                stroke_width,
                stroke_color,
                stroke_open,
                stroke_editing,
                state.read(cx).num_field_focus_for("opt-stroke-width"),
                stroke_panel_bounds,
                cx,
            ),
        ));
    if bar_fits(SHAPE_MORE_MIN) {
        if kind == ShapeKind::Rect {
            row = row.child(divider()).child(radius_field(
                radius,
                editing.clone(),
                state.read(cx).num_field_focus_for("opt-shape-radius"),
                cx,
            ));
        }
        if kind == ShapeKind::Line {
            row = row.child(divider()).child(shape_arrow_toggle(arrow, cx));
        }
    } else if kind == ShapeKind::Rect || kind == ShapeKind::Line {
        let mut body = gpui_kit::base::v_flex().gap(px(GAP));
        if kind == ShapeKind::Rect {
            body = body.child(inspector_field_row(
                String::from(t!("properties.cornerRadius")),
                radius_field(
                    radius,
                    editing,
                    state.read(cx).num_field_focus_for("opt-shape-radius"),
                    cx,
                ),
            ));
        }
        if kind == ShapeKind::Line {
            body = body.child(shape_arrow_toggle(arrow, cx));
        }
        *more = Some(more_dropdown_overflow(
            state.read(cx).more_open,
            radius != 0.0 || arrow,
            224.0,
            MoreSurface::Inspector,
            state,
            cx,
            body,
        ));
    }
    row
}

/// The shape-kind icon that names the active kind.
fn shape_kind_icon(kind: ShapeKind) -> &'static [u8] {
    match kind {
        ShapeKind::Rect => icons::RECTANGLE,
        ShapeKind::Ellipse => icons::CIRCLE,
        ShapeKind::Line => icons::SHAPE_LINE,
        ShapeKind::Triangle => icons::SHAPE_TRIANGLE,
        ShapeKind::Star => icons::SHAPE_STAR,
        ShapeKind::BlockArrow => icons::SHAPE_ARROW,
        ShapeKind::Heart => icons::SHAPE_HEART,
        ShapeKind::Diamond => icons::SHAPE_DIAMOND,
        ShapeKind::SpeechBubble => icons::SHAPE_BUBBLE,
        ShapeKind::Hexagon => icons::SHAPE_HEXAGON,
    }
}

/// Everything the unified Fill control renders from.
struct ShapeFillView {
    mode: ShapeFillKind,
    solid: [u8; 4],
    from: Hsla,
    to: Hsla,
    radial: bool,
    preset_label: String,
    preset_index: usize,
    preset_prefix: String,
    type_options: &'static [&'static str],
    preset_options: &'static [&'static str],
    cursor: usize,
    open: Option<&'static str>,
    reverse: bool,
    fg_transparent: bool,
}

/// `[<swatch> Fill ▾]`: one popover owns mode, colour and gradient, so nothing clips.
fn shape_fill_control(
    state: &gpui_kit::Entity<AppState>,
    view: ShapeFillView,
    cx: &Context<crate::app::App>,
) -> impl IntoElement {
    let open = state.read(cx).fill_popover_open;
    let trigger = div()
        .id("opt-fill-popover")
        .test_support()
        .h(px(CTRL_H))
        .flex_shrink_0()
        .h_flex()
        .items_center()
        .gap(px(GAP))
        .rounded(px(RADIUS))
        .border_1()
        .border_color(if open {
            color::FIELD_BORDER
        } else {
            color::BORDER
        })
        .bg(if open {
            color::FIELD
        } else {
            color::FIELD.opacity(0.7)
        })
        .px(px(PILL_PX))
        .text_size(px(TEXT_SM))
        .font_weight(FontWeight(500.))
        .hover(|el| el.bg(ui::HOVER_FILL))
        .on_click(cx.listener(|app, _: &gpui_kit::ClickEvent, window, cx| {
            app.toggle_fill_popover(window, cx);
        }))
        .child(fill_mode_swatch(view.mode, view.solid, view.from, view.to))
        .child(
            div()
                .text_color(color::TEXT_DIM)
                .child(String::from(t!("tools.fill"))),
        )
        .child(chevron_175());
    let mut wrapper = div().relative().flex_shrink_0().child(trigger);
    if open {
        wrapper = wrapper.child(gpui_kit::deferred(SelectPanelSurface::new(
            shape_fill_panel(state, view, cx),
            state.read(cx).bounds.fill_panel.clone(),
        )));
    }
    wrapper
}

/// The fill-mode glyph: a solid chip, a gradient chip or a hollow chip.
fn fill_mode_swatch(mode: ShapeFillKind, solid: [u8; 4], from: Hsla, to: Hsla) -> Div {
    let chip = div()
        .size(px(14.0))
        .flex_shrink_0()
        .rounded(px(3.0))
        .border_1()
        .border_color(color::BORDER);
    match mode {
        ShapeFillKind::Solid => chip.bg(crate::palette::hsla(solid)),
        ShapeFillKind::Gradient => chip.bg(linear_gradient(
            90.0,
            linear_color_stop(from, 0.0),
            linear_color_stop(to, 1.0),
        )),
        ShapeFillKind::None => chip,
    }
}

fn shape_fill_panel(
    state: &gpui_kit::Entity<AppState>,
    view: ShapeFillView,
    cx: &Context<crate::app::App>,
) -> impl IntoElement {
    let labels = fill_mode_option_labels(crate::i18n::locale());
    let open = view.open;
    let type_active = if open == Some("opt-gradient-type") {
        view.cursor
    } else {
        usize::from(view.radial)
    };
    let preset_active = if open == Some("opt-gradient-preset") {
        view.cursor
    } else {
        view.preset_index
    };
    let mode_row = div()
        .id("opt-fill-mode")
        .test_support()
        .flex_shrink_0()
        .child(bar_segmented(vec![
            bar_segment(
                "opt-fill-solid",
                labels.first().map(|label| label.to_string()),
                None,
                view.mode == ShapeFillKind::Solid,
                cx,
                |app, cx| app.choose_select("opt-fill-mode", 0, cx),
            ),
            bar_segment(
                "opt-fill-gradient",
                labels.get(1).map(|label| label.to_string()),
                None,
                view.mode == ShapeFillKind::Gradient,
                cx,
                |app, cx| app.choose_select("opt-fill-mode", 1, cx),
            ),
            bar_segment(
                "opt-fill-none",
                labels.get(2).map(|label| label.to_string()),
                None,
                view.mode == ShapeFillKind::None,
                cx,
                |app, cx| app.choose_select("opt-fill-mode", 2, cx),
            ),
        ]));
    let mut panel = div()
        .id("opt-fill-panel")
        .test_support()
        .absolute()
        .top(px(CTRL_H + 6.0))
        .left(px(0.0))
        .w(px(244.0))
        .flex()
        .flex_col()
        .gap(px(GAP))
        .rounded(px(6.0))
        .border_1()
        .border_color(color::BORDER)
        .bg(color::PANEL)
        .p(px(PILL_PX))
        .occlude()
        .shadow(ui::shadow_popover())
        .child(tooltip(
            state,
            "opt-fill-mode",
            String::from(t!("tools.options.fillMode")),
            None,
            cx,
            mode_row,
        ));
    if view.mode == ShapeFillKind::Solid {
        panel = panel.child(tooltip(
            state,
            "opt-fill-color",
            String::from(t!("tools.options.fillColor")),
            None,
            cx,
            fill_swatch(view.solid, cx),
        ));
    }
    if view.mode == ShapeFillKind::Gradient {
        let (from_target, to_target) = gradient_stop_targets(view.fg_transparent, view.reverse);
        panel = panel
            .child(live_select(
                "opt-gradient-type",
                None,
                None,
                view.type_options[usize::from(view.radial)].to_string(),
                view.type_options,
                type_active,
                open == Some("opt-gradient-type"),
                state.read(cx).bounds.select_panel.clone(),
                cx,
            ))
            .child(live_select(
                "opt-gradient-preset",
                None,
                Some(view.preset_prefix.as_str()),
                view.preset_label.clone(),
                view.preset_options,
                preset_active,
                open == Some("opt-gradient-preset"),
                state.read(cx).bounds.select_panel.clone(),
                cx,
            ))
            .child(
                h_flex()
                    .flex_shrink_0()
                    .items_center()
                    .gap(px(ITEM_GAP))
                    .child(clickable_swatch(
                        "opt-shape-gradient-from",
                        view.from,
                        from_target,
                        cx,
                    ))
                    .child(
                        div()
                            .id("opt-shape-gradient-strip")
                            .test_support()
                            .on_click(cx.listener(|app, _: &gpui_kit::ClickEvent, window, cx| {
                                app.open_color_picker(
                                    crate::state::ColorTarget::Foreground,
                                    window,
                                    cx,
                                );
                            }))
                            .child(gradient_strip(view.from, view.to)),
                    )
                    .child(clickable_swatch(
                        "opt-shape-gradient-to",
                        view.to,
                        to_target,
                        cx,
                    )),
            )
            .child(reverse_button(view.reverse, cx));
    }
    panel
}

#[cfg(test)]
mod shape_preview_tests {
    use super::*;
    use photrez_core::document::layer_params::{
        ShapeFill, ShapeFillKind, ShapeGradient, ShapeGradientKind, ShapeGradientStop, ShapeParams,
    };

    #[test]
    fn fill_mode_options_are_localized_in_index_order() {
        assert_eq!(
            FILL_MODE_OPTIONS,
            [
                "tools.options.fillSolid",
                "tools.options.fillGradient",
                "tools.options.fillNone",
            ]
        );
        for locale in crate::i18n::locales().iter().copied() {
            let labels = fill_mode_option_labels(locale);
            for (label, key) in labels.iter().zip(FILL_MODE_OPTIONS) {
                assert_eq!(
                    *label,
                    crate::i18n::t_in(locale, key),
                    "{}: option label for {key}",
                    locale.code()
                );
            }
        }
    }

    /// RED: the gradient menus used fixed English labels in every locale.
    /// GREEN: their localized catalog keys keep the same indices.
    #[test]
    fn gradient_option_labels_are_localized_in_index_order() {
        assert_eq!(
            GRADIENT_TYPE_OPTION_KEYS,
            ["tools.options.linear", "tools.options.radial"]
        );
        assert_eq!(
            GRADIENT_PRESET_OPTION_KEYS,
            ["tools.options.fgBg", "tools.options.fgTransparent"]
        );
        for locale in crate::i18n::locales().iter().copied() {
            let (types, presets) = gradient_option_labels(locale);
            for (labels, keys) in [
                (types, &GRADIENT_TYPE_OPTION_KEYS),
                (presets, &GRADIENT_PRESET_OPTION_KEYS),
            ] {
                for (label, key) in labels.iter().zip(keys) {
                    assert_eq!(
                        *label,
                        crate::i18n::t_in(locale, key),
                        "{}: gradient option label for {key}",
                        locale.code()
                    );
                }
            }
        }
    }

    fn close(a: Hsla, b: Hsla) -> bool {
        (a.h - b.h).abs() < 1e-4
            && (a.s - b.s).abs() < 1e-4
            && (a.l - b.l).abs() < 1e-4
            && (a.a - b.a).abs() < 1e-4
    }

    fn selected(kind: ShapeFillKind, gradient: Option<ShapeGradient>) -> ShapeParams {
        ShapeParams {
            fill: ShapeFill {
                kind,
                color: "#123456".into(),
                gradient,
            },
            ..ShapeParams::default()
        }
    }

    /// RED: the type selector read the tool's radial flag even for a selected
    /// shape, so a stored linear shape showed Radial while the flag was on.
    /// GREEN: the stored kind wins; only a shape with no stored gradient uses
    /// the tool flag.
    #[test]
    fn gradient_type_selector_uses_the_stored_kind() {
        let linear = selected(
            ShapeFillKind::Gradient,
            Some(ShapeGradient {
                kind: ShapeGradientKind::Linear,
                ..ShapeGradient::default()
            }),
        );
        assert!(!selected_gradient_radial(Some(&linear), true));

        let radial = selected(
            ShapeFillKind::Gradient,
            Some(ShapeGradient {
                kind: ShapeGradientKind::Radial,
                ..ShapeGradient::default()
            }),
        );
        assert!(selected_gradient_radial(Some(&radial), false));

        assert!(selected_gradient_radial(None, true));
        let no_stored = selected(ShapeFillKind::Gradient, None);
        assert!(!selected_gradient_radial(Some(&no_stored), false));
    }

    /// RED: a selected shape showed the drawing preset, even when its stops
    /// were transparent or custom. GREEN: only absent selection uses defaults.
    #[test]
    fn selected_shape_preset_comes_from_its_stops() {
        const FG: [u8; 4] = [0x12, 0x34, 0x56, 255];
        const BG: [u8; 4] = [0xab, 0xcd, 0xef, 255];
        let fg_bg = selected(
            ShapeFillKind::Gradient,
            Some(ShapeGradient {
                stops: vec![
                    ShapeGradientStop {
                        position: 0.0,
                        color: "#123456".into(),
                    },
                    ShapeGradientStop {
                        position: 1.0,
                        color: "#abcdef".into(),
                    },
                ],
                ..ShapeGradient::default()
            }),
        );
        assert_eq!(
            selected_gradient_preset(Some(&fg_bg), true, FG, BG),
            GradientPresetSelection::FgBg
        );

        // RED: the layer's stale solid fill colour decided the preset, so a
        // foreground change showed Custom for the still-selected preset.
        // GREEN: the stops are compared with the drawing colours.
        let mut drifted = fg_bg.clone();
        drifted.fill.color = "#ff0000".into();
        assert_eq!(
            selected_gradient_preset(Some(&drifted), false, FG, BG),
            GradientPresetSelection::FgBg,
            "a stale solid fill colour must not hide the preset"
        );

        let transparent = selected(
            ShapeFillKind::Gradient,
            Some(ShapeGradient {
                stops: vec![
                    ShapeGradientStop {
                        position: 0.0,
                        color: "#123456".into(),
                    },
                    ShapeGradientStop {
                        position: 1.0,
                        color: "#12345600".into(),
                    },
                ],
                ..ShapeGradient::default()
            }),
        );
        assert_eq!(
            selected_gradient_preset(Some(&transparent), false, FG, BG),
            GradientPresetSelection::FgTransparent
        );

        let custom = selected(
            ShapeFillKind::Gradient,
            Some(ShapeGradient {
                stops: vec![
                    ShapeGradientStop {
                        position: 0.0,
                        color: "#123456".into(),
                    },
                    ShapeGradientStop {
                        position: 0.5,
                        color: "#abcdef".into(),
                    },
                    ShapeGradientStop {
                        position: 1.0,
                        color: "#fedcba".into(),
                    },
                ],
                ..ShapeGradient::default()
            }),
        );
        assert_eq!(
            selected_gradient_preset(Some(&custom), false, FG, BG),
            GradientPresetSelection::Custom
        );
        let custom_pair = selected(
            ShapeFillKind::Gradient,
            Some(ShapeGradient {
                stops: vec![
                    ShapeGradientStop {
                        position: 0.0,
                        color: "#ff0000".into(),
                    },
                    ShapeGradientStop {
                        position: 1.0,
                        color: "#0000ff".into(),
                    },
                ],
                ..ShapeGradient::default()
            }),
        );
        assert_eq!(
            selected_gradient_preset(Some(&custom_pair), true, FG, BG),
            GradientPresetSelection::Custom
        );
        assert_eq!(
            selected_gradient_preset(None, true, FG, BG),
            GradientPresetSelection::FgTransparent
        );
        assert_eq!(
            selected_gradient_preset(None, false, FG, BG),
            GradientPresetSelection::FgBg
        );
    }

    #[test]
    fn edit_mode_preview_uses_the_selected_gradient_stops() {
        let gradient = ShapeGradient {
            stops: vec![
                ShapeGradientStop {
                    position: 0.0,
                    color: "#ff0000".into(),
                },
                ShapeGradientStop {
                    position: 1.0,
                    color: "#0000ff".into(),
                },
            ],
            ..ShapeGradient::default()
        };
        let fg = [20, 200, 10, 255];
        let bg = [10, 20, 200, 255];
        let (from, to) = shape_preview_endpoints(
            Some(&selected(ShapeFillKind::Gradient, Some(gradient))),
            fg,
            bg,
            false,
            false,
        );
        assert!(close(from, crate::palette::hsla([255, 0, 0, 255])));
        assert!(close(to, crate::palette::hsla([0, 0, 255, 255])));
        assert!(!close(from, crate::palette::hsla(fg)));
    }

    #[test]
    fn transparent_eight_digit_stops_keep_their_own_colours() {
        let gradient = ShapeGradient {
            stops: vec![
                ShapeGradientStop {
                    position: 0.0,
                    color: "#ff000080".into(),
                },
                ShapeGradientStop {
                    position: 1.0,
                    color: "#0000ff".into(),
                },
            ],
            ..ShapeGradient::default()
        };
        let (from, to) = shape_preview_endpoints(
            Some(&selected(ShapeFillKind::Gradient, Some(gradient))),
            [20, 200, 10, 255],
            [10, 20, 200, 255],
            false,
            false,
        );
        assert!(close(from, crate::palette::hsla([255, 0, 0, 128])));
        assert!(close(to, crate::palette::hsla([0, 0, 255, 255])));
    }

    #[test]
    fn draw_mode_and_solid_selection_keep_the_swatch_preview() {
        let fg = [20, 200, 10, 255];
        let bg = [10, 20, 200, 255];
        for params in [
            None,
            Some(selected(ShapeFillKind::Gradient, None)),
            Some(selected(
                ShapeFillKind::Solid,
                Some(ShapeGradient::default()),
            )),
        ] {
            let (from, to) = shape_preview_endpoints(params.as_ref(), fg, bg, false, false);
            assert!(close(from, crate::palette::hsla(fg)));
            assert!(close(to, crate::palette::hsla(bg)));
        }
    }

    /// RED: the no-shape fallback used `gradient_preview`, which ignores
    /// Reverse when the FG-to-transparent preset is on. The shape fill sets
    /// that preset first, then Reverse swaps the ends, so the strip showed
    /// foreground fading out where the fill runs transparent to foreground.
    /// GREEN: the fallback applies the preset before Reverse.
    #[test]
    fn transparent_fallback_honours_reverse_in_paint_order() {
        let fg = [20, 200, 10, 255];
        let bg = [10, 20, 200, 255];
        let transparent_fg = [20, 200, 10, 0];

        let (from, to) = shape_preview_endpoints(None, fg, bg, true, false);
        assert!(close(from, crate::palette::hsla(fg)));
        assert!(close(to, crate::palette::hsla(transparent_fg)));

        let (from, to) = shape_preview_endpoints(None, fg, bg, true, true);
        assert!(close(from, crate::palette::hsla(transparent_fg)));
        assert!(close(to, crate::palette::hsla(fg)));

        let (from, to) = shape_preview_endpoints(None, fg, bg, false, true);
        assert!(close(from, crate::palette::hsla(bg)));
        assert!(close(to, crate::palette::hsla(fg)));
    }
}
