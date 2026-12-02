//! The Shape bar: kind options, their labels and indices, and the fill, stroke
//! and radius controls.
use rust_i18n::t;

use super::*;
use crate::state::ShapeFillMode;
use photrez_core::document::layer_params::{ShapeGradientKind, ShapeParams};

pub(super) const SHAPE_KIND_OPTIONS: [&str; 10] = [
    "Rect", "Ellipse", "Line", "Triangle", "Star", "Arrow", "Heart", "Diamond", "Bubble", "Hexagon",
]; // i18n-exempt: not in catalog

const FILL_MODE_OPTIONS: [&str; 3] = [
    "tools.options.fillSolid",
    "tools.options.fillGradient",
    "tools.options.fillNone",
];

fn fill_mode_option_labels(locale: crate::i18n::Locale) -> &'static [&'static str] {
    static EN: std::sync::OnceLock<[&'static str; 3]> = std::sync::OnceLock::new();
    static ID: std::sync::OnceLock<[&'static str; 3]> = std::sync::OnceLock::new();
    static BJN: std::sync::OnceLock<[&'static str; 3]> = std::sync::OnceLock::new();

    let (cache, locale) = match locale {
        crate::i18n::Locale::En => (&EN, crate::i18n::Locale::En),
        crate::i18n::Locale::Id => (&ID, crate::i18n::Locale::Id),
        crate::i18n::Locale::Bjn => (&BJN, crate::i18n::Locale::Bjn),
        crate::i18n::Locale::Catalog(_) => (&EN, crate::i18n::Locale::En),
    };
    // ponytail: live_select requires static labels, so cache at most nine
    // translated strings for the three embedded locales.
    cache.get_or_init(|| {
        FILL_MODE_OPTIONS
            .map(|key| Box::leak(crate::i18n::t_in(locale, key).into_boxed_str()) as &'static str)
    })
}

fn fill_mode_index(mode: ShapeFillMode) -> usize {
    match mode {
        ShapeFillMode::Solid => 0,
        ShapeFillMode::Gradient => 1,
        ShapeFillMode::None => 2,
    }
}

fn fill_mode_label(mode: ShapeFillMode) -> String {
    match mode {
        ShapeFillMode::Solid => String::from(t!("tools.fill")),
        ShapeFillMode::Gradient => String::from(t!("tools.gradient")),
        ShapeFillMode::None => String::from(t!("tools.options.none")),
    }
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

pub(super) fn shape_label(kind: ShapeTool) -> &'static str {
    match kind {
        ShapeTool::Rect => "Rect",
        ShapeTool::Ellipse => "Ellipse",
        ShapeTool::Line => "Line",
        ShapeTool::Triangle => "Triangle",
        ShapeTool::Star => "Star",
        ShapeTool::BlockArrow => "Arrow",
        ShapeTool::Heart => "Heart",
        ShapeTool::Diamond => "Diamond",
        ShapeTool::SpeechBubble => "Bubble",
        ShapeTool::Hexagon => "Hexagon",
    }
}

pub(super) fn shape_kind_index(kind: ShapeTool) -> usize {
    match kind {
        ShapeTool::Rect => 0,
        ShapeTool::Ellipse => 1,
        ShapeTool::Line => 2,
        ShapeTool::Triangle => 3,
        ShapeTool::Star => 4,
        ShapeTool::BlockArrow => 5,
        ShapeTool::Heart => 6,
        ShapeTool::Diamond => 7,
        ShapeTool::SpeechBubble => 8,
        ShapeTool::Hexagon => 9,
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
    use photrez_core::document::layer_params::ShapeFillKind;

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
            layer.map_or(s.shape_kind, |params| {
                crate::app::tool_settings::shape_tool_for_kind(&params.kind)
            }),
            s.open_select,
            s.select_cursor,
            layer.map_or(s.shape_fill_mode, |params| match params.fill.kind {
                ShapeFillKind::Gradient => ShapeFillMode::Gradient,
                ShapeFillKind::Solid => ShapeFillMode::Solid,
                ShapeFillKind::None => ShapeFillMode::None,
            }),
            layer
                .and_then(|params| crate::palette::parse_hex(&params.fill.color))
                .unwrap_or(s.fg_color),
            s.fg_color,
            s.bg_color,
            selected_gradient_radial(layer, s.gradient_radial),
            s.gradient_fg_transparent,
            s.gradient_reverse,
            layer.map_or(s.shape_stroke, |params| params.stroke.enabled),
            layer.map_or(s.shape_stroke_width, |params| params.stroke.width),
            layer
                .and_then(|params| crate::palette::parse_hex(&params.stroke.color))
                .unwrap_or(s.shape_stroke_color),
            s.stroke_popover_open,
            s.num_field
                .as_ref()
                .filter(|field| field.id == "opt-stroke-width")
                .map(|field| field.buffer.clone()),
            s.stroke_panel_bounds.clone(),
            layer.map_or(s.shape_radius, |params| params.radius),
            layer.map_or(s.shape_arrow_head, |params| params.arrow_head),
            s.num_field
                .as_ref()
                .filter(|field| field.id == "opt-shape-radius")
                .map(|field| field.buffer.clone()),
        )
    };
    let (gradient_from, gradient_to) = shape_preview_endpoints(
        state.read(cx).selected_shape.as_ref(),
        fg_color,
        bg_color,
        fg_transparent,
        reverse,
    );
    let gradient_type_prefix = format!("{}: ", t!("tools.options.gradientType"));
    let gradient_preset_prefix = format!("{}: ", t!("tools.options.gradientPreset"));
    let row = row
        .child(tool_pill(
            icons::with_stroke(icons::RECTANGLE, STROKE_PILL),
            PILL_LABEL_SHAPE.to_string(),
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
                Some(icons::RECTANGLE),
                None,
                if kind == ShapeTool::Rect {
                    String::from(t!("tools.options.shapes.rect"))
                } else {
                    shape_label(kind).to_string()
                },
                &SHAPE_KIND_OPTIONS,
                if open == Some("opt-shape-kind") {
                    cursor
                } else {
                    shape_kind_index(kind)
                },
                open == Some("opt-shape-kind"),
                state.read(cx).select_panel_bounds.clone(),
                cx,
            ),
        ))
        .child(divider())
        .child(tooltip(
            state,
            "opt-fill-mode",
            String::from(t!("tools.options.fillMode")),
            None,
            cx,
            live_select(
                "opt-fill-mode",
                None,
                None,
                fill_mode_label(fill_mode),
                fill_mode_option_labels(crate::i18n::locale()),
                if open == Some("opt-fill-mode") {
                    cursor
                } else {
                    fill_mode_index(fill_mode)
                },
                open == Some("opt-fill-mode"),
                state.read(cx).select_panel_bounds.clone(),
                cx,
            ),
        ))
        .when(fill_mode == ShapeFillMode::Solid, |el| {
            el.child(tooltip(
                state,
                "opt-fill-color",
                String::from(t!("tools.options.fillColor")),
                None,
                cx,
                fill_swatch(fill_color, cx),
            ))
        })
        .when(fill_mode == ShapeFillMode::Gradient, |el| {
            el.child(divider())
                .child(live_select(
                    "opt-gradient-type",
                    None,
                    Some(gradient_type_prefix.as_str()),
                    if radial {
                        String::from(t!("tools.options.radial"))
                    } else {
                        String::from(t!("tools.options.linear"))
                    },
                    &["Linear", "Radial"],
                    if open == Some("opt-gradient-type") {
                        cursor
                    } else if radial {
                        1
                    } else {
                        0
                    },
                    open == Some("opt-gradient-type"),
                    state.read(cx).select_panel_bounds.clone(),
                    cx,
                ))
                .child(live_select(
                    "opt-gradient-preset",
                    None,
                    Some(gradient_preset_prefix.as_str()),
                    if fg_transparent {
                        String::from(t!("tools.options.fgTransparent"))
                    } else {
                        String::from(t!("tools.options.fgBg"))
                    },
                    &["FG to BG", "FG to transparent"],
                    if open == Some("opt-gradient-preset") {
                        cursor
                    } else if fg_transparent {
                        1
                    } else {
                        0
                    },
                    open == Some("opt-gradient-preset"),
                    state.read(cx).select_panel_bounds.clone(),
                    cx,
                ))
                .child(
                    h_flex()
                        .flex_shrink_0()
                        .items_center()
                        .gap(px(ITEM_GAP))
                        .child(round_swatch(gradient_from))
                        .child(gradient_strip(gradient_from, gradient_to))
                        .child(round_swatch(gradient_to)),
                )
                .when(show_main_controls(), |el| el.child(reverse_button(cx)))
        })
        .child(divider())
        .child(tooltip(
            state,
            "opt-shape-stroke",
            String::from(t!("tools.options.strokeOptions")),
            None,
            cx,
            stroke_control(
                state,
                stroke,
                stroke_width,
                stroke_color,
                stroke_open,
                stroke_editing,
                state.read(cx).num_field_focus_for("opt-stroke-width"),
                stroke_panel_bounds,
                cx,
            ),
        ))
        .when(kind == ShapeTool::Rect, |el| {
            el.child(divider()).child(radius_field(
                radius,
                editing,
                state.read(cx).num_field_focus_for("opt-shape-radius"),
                cx,
            ))
        })
        .when(kind == ShapeTool::Line, |el| {
            el.child(divider()).child(shape_arrow_toggle(arrow, cx))
        });
    if show_more_dropdown() && fill_mode == ShapeFillMode::Gradient {
        // The inline row is clipped at the reference width; Reverse stays
        // reachable through the same More surface other variants use.
        *more = Some(more_dropdown_overflow(
            state.read(cx).more_open,
            state,
            cx,
            gpui_kit::base::v_flex().child(reverse_button(cx)),
        ));
    }
    row
}

/// RED proof: the preview used to pass the tool's default swatches to
/// `gradient_preview` even in edit mode, so a selected shape with its own
/// gradient showed the wrong strip. Make the selected-stops branch unreachable
/// and the first test below fails.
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
