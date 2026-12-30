use gpui_kit::base::{StyledExt, h_flex};
use gpui_kit::component::Icon;
use gpui_kit::prelude::*;
use gpui_kit::{
    BoxShadow, Div, FontWeight, Hsla, Stateful, TestSupportExt, checkerboard, div, hsla,
    linear_color_stop, linear_gradient, px,
};

use crate::components::ui;
use crate::icons;
use crate::state::{AppState, ToolId};
use crate::tokens::color;

pub(crate) mod controls;
mod move_group;
mod overflow;
mod select_surface;
pub(crate) mod slider_surface;
mod variants;
mod widgets;
use self::controls::*;
use self::move_group::*;
use self::overflow::*;
pub(crate) use self::select_surface::SelectPanelSurface;
pub(crate) use self::variants::editing_value;
use self::variants::fade_in_row;
use self::widgets::*;

const BAR_H: f32 = 38.0;

const BAR_PX: f32 = 12.0;

const GAP: f32 = 6.0;

const ITEM_GAP: f32 = 4.0;

const ICON_GAP: f32 = 2.0;

const CTRL_H: f32 = 24.0;

const BTN: f32 = 24.0;

const RADIUS: f32 = 4.0;

const RADIUS_SM: f32 = 3.0;

const PILL_PX: f32 = 8.0;

const FIELD_PX: f32 = 6.0;

const MR_LABEL: f32 = 4.0;

const DIV_H: f32 = 14.0;

const DIV_W: f32 = 1.0;

const ICON_SM: f32 = 12.0;

const ICON_MD: f32 = 14.0;

const ICON_LG: f32 = 16.0;

const TEXT_SM: f32 = 11.0;

const TEXT_XS: f32 = 10.0;

const TEXT_MD: f32 = 12.0;

const FIELD_W_XY: f32 = 82.0;

const FIELD_W_WH: f32 = 78.0;

const FIELD_W_R: f32 = 72.0;

const PAINT_INPUT_W: f32 = 44.0;

const PAINT_INPUT_W_SM: f32 = 36.0;

const TOLERANCE_FIELD_W: f32 = 44.0;

const TOLERANCE_SLIDER_W: f32 = 96.0;

const STRIP_H: f32 = 20.0;

const STRIP_W: f32 = 96.0;

const DOT: f32 = 10.0;

const SWATCH_FILL: f32 = 22.0;

const STROKE_PILL_W: f32 = 116.0;

const STROKE_VAL_W: f32 = 34.0;

const SIZE_INPUT_W: f32 = 38.0;

const RADIUS_INPUT_W: f32 = 34.0;

const ACTION_PX: f32 = 10.0;

/// The 72px brush slider is hidden at the 781px baseline.
const BRUSH_SLIDER_W: f32 = 72.0;
const BRUSH_SLIDER_H: f32 = 24.0;

const STROKE_PILL: f32 = 1.75;
const STROKE_DROPDOWN: f32 = 2.0;
const STROKE_ICON: f32 = 2.0;

/// Inactive button backgrounds.
const FIELD_40: Hsla = Hsla {
    h: color::FIELD.h,
    s: color::FIELD.s,
    l: color::FIELD.l,
    a: 0.40,
};

/// The unchecked checkbox square.
const FIELD_80: Hsla = Hsla {
    h: color::FIELD.h,
    s: color::FIELD.s,
    l: color::FIELD.l,
    a: 0.80,
};

/// Shadow tint on the checked square and active chips.
const SHADOW_XS: Hsla = Hsla {
    h: 0.0,
    s: 0.0,
    l: 0.0,
    a: 0.05,
};

/// The accent color at 20% opacity is used for active toggles and the swatch ring.
const ACCENT_20: Hsla = Hsla {
    h: color::ACCENT.h,
    s: color::ACCENT.s,
    l: color::ACCENT.l,
    a: 0.20,
};

/// The gradient strip's background is #1A1A1A.
const STRIP_BG: Hsla = Hsla {
    h: 0.0,
    s: 0.0,
    l: 0.101961,
    a: 1.0,
};

/// The gradient strip's checkerboard light square is #2A2A2A.
const STRIP_CHECK: Hsla = Hsla {
    h: 0.0,
    s: 0.0,
    l: 0.164706,
    a: 1.0,
};

const PILL_LABEL_MOVE_KEY: &str = "tools.move";
const PILL_LABEL_SELECT_KEY: &str = "tools.select";
const PILL_LABEL_BRUSH_KEY: &str = "tools.brush";
const PILL_LABEL_ERASER_KEY: &str = "tools.eraser";
const PILL_LABEL_EYEDROPPER_KEY: &str = "tools.eyedropper";
const PILL_LABEL_GRADIENT_KEY: &str = "tools.gradient";
const PILL_LABEL_TEXT_KEY: &str = "tools.text";
const PILL_LABEL_CROP_KEY: &str = "tools.crop";

const GRADIENT_PRESET_KEY: &str = "tools.options.fgBg";
const BOX_MODE: &str = "Auto Width"; // i18n-exempt: not in catalog

const TOLERANCE_PRESETS: [&str; 5] = ["0", "16", "32", "64", "128"];
const TOLERANCE_IDS: [&str; 5] = [
    "opt-tol-0",
    "opt-tol-16",
    "opt-tol-32",
    "opt-tol-64",
    "opt-tol-128",
];

thread_local! {
    /// Baseline option bar width: 781px.
    #[allow(
        clippy::missing_const_for_thread_local,
        reason = "the initializer already uses a const block",
    )]
    static BAR_WIDTH: std::cell::Cell<f32> = const { std::cell::Cell::new(781.0) };
}

fn set_bar_width(width: f32) {
    BAR_WIDTH.with(|cell| cell.set(width.max(0.0)));
}

fn bar_width() -> f32 {
    BAR_WIDTH.with(std::cell::Cell::get)
}

const BAR_PAD_X: f32 = 12.0;

/// Queries use content width: 885px outer width minus 24px padding gives 861px at a 1536px viewport.
fn bar_content_width() -> f32 {
    (bar_width() - 2.0 * BAR_PAD_X).max(0.0)
}

/// The tool rail's width: the option bar starts at its right edge.
pub(super) const RAIL_W: f32 = 52.0;

/// Per-tool content-width budgets, measured from each bar's control set.
// Move controls (755) + gap (6) + Align/Flip/Reset with 960px labels (345) = 1106 -> 1120.
pub(super) const MOVE_MAIN_MIN: f32 = 1120.0;
pub(super) const SELECTION_ACTIONS_MIN: f32 = 820.0;
pub(super) const BRUSH_SECONDARY_MIN: f32 = 640.0;
pub(super) const BRUSH_SLIDER_MIN: f32 = 820.0;
pub(super) const ERASER_SECONDARY_MIN: f32 = 700.0;
pub(super) const ERASER_SLIDER_MIN: f32 = 850.0;
pub(super) const CROP_INLINE_MIN: f32 = 680.0;
pub(super) const CROP_GUIDES_MIN: f32 = 800.0;
pub(super) const CROP_CLASSIC_MIN: f32 = 960.0;
pub(super) const TEXT_BOX_MIN: f32 = 720.0;
pub(super) const TEXT_STYLE_MIN: f32 = 830.0;
pub(super) const TEXT_STROKE_MIN: f32 = 580.0;
pub(super) const PAINT_PRESETS_MIN: f32 = 660.0;
pub(super) const GRADIENT_SECONDARY_MIN: f32 = 620.0;
pub(super) const SHAPE_MORE_MIN: f32 = 480.0;

/// Whether the bar can afford a group that needs `min_width` content pixels.
pub(super) fn bar_fits(min_width: f32) -> bool {
    bar_content_width() >= min_width
}

/// Show selection and group captions at content widths of 960px or more.
pub(super) fn show_group_labels_960() -> bool {
    bar_content_width() >= 960.0
}

/// The canvas column's right edge in window coordinates.
pub(super) fn canvas_right() -> f32 {
    RAIL_W + bar_width()
}

/// Whether the Crop bar's Cancel/Apply sit in the pinned right zone; they always do.
pub(super) fn crop_actions_pinned(state: &AppState) -> bool {
    state.active_tool == ToolId::Crop
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct BrushParams {
    pub icon: &'static [u8],
    pub label: &'static str,
    pub size: &'static str,
    pub hardness: &'static str,
}

pub fn brush_params(eraser: bool) -> BrushParams {
    if eraser {
        BrushParams {
            icon: icons::ERASER,
            label: PILL_LABEL_ERASER_KEY,
            size: "32",
            hardness: "100",
        }
    } else {
        BrushParams {
            icon: icons::BRUSH,
            label: PILL_LABEL_BRUSH_KEY,
            size: "20",
            hardness: "80",
        }
    }
}

pub fn render(
    state: &gpui_kit::Entity<AppState>,
    width: f32,
    committed_selection: Option<photrez_core::document::content::SelectionState>,
    has_copyable_selection: bool,
    has_selection_clipboard: bool,
    transform_readout: Option<crate::state::LayerTransformReadout>,
    cx: &Context<crate::app::App>,
) -> impl IntoElement {
    set_bar_width(width);
    let active_tool = state.read(cx).active_tool;
    let (row, more) = fade_in_row(
        state,
        &active_tool,
        committed_selection,
        has_copyable_selection,
        has_selection_clipboard,
        transform_readout,
        cx,
    );
    let mut bar = h_flex()
        .w_full()
        .id("option-bar-root")
        .test_support()
        .h(px(BAR_H))
        .flex_shrink_0()
        .items_center()
        .gap(px(GAP))
        .border_b_1()
        .border_color(color::BORDER)
        .bg(color::TOOLBAR)
        .px(px(BAR_PX))
        .font_family(ui::FONT_UI)
        // The controls zone gives way first; More and the pinned actions stay.
        .child(
            div()
                .flex_shrink(1.0)
                .min_w(px(0.0))
                .overflow_hidden()
                .child(row),
        );
    if let Some(trigger) = more {
        bar = bar.child(trigger);
    }
    if active_tool == ToolId::Crop && crop_actions_pinned(state.read(cx)) {
        bar = bar.child(div().flex_1()).child(
            h_flex()
                .flex_shrink_0()
                .items_center()
                .gap(px(GAP))
                .child(cancel_button(cx))
                .child(apply_button(cx)),
        );
    }
    bar
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct CropParams {
    pub pill_label: &'static str,
    pub ratio_prefix: &'static str,
    pub ratio_value: &'static str,
    pub delete_id: &'static str,
    pub delete_label: &'static str,
    pub delete_checked: bool,
    pub fill_id: &'static str,
    pub fill_label: &'static str,
    pub fill_checked: bool,
    pub use_bg_label: &'static str,
    pub cancel_label: &'static str,
    pub apply_label: &'static str,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::t;

    #[test]
    fn brush_params_brush_defaults() {
        let p = brush_params(false);
        assert!(p.icon == icons::BRUSH, "brush must use the BRUSH icon");
        assert_eq!(p.label, PILL_LABEL_BRUSH_KEY);
        assert_eq!(t(p.label), "Brush");
        assert_eq!(p.size, "20");
        assert_eq!(p.hardness, "80");
    }

    #[test]
    fn brush_params_eraser_branch() {
        let p = brush_params(true);
        assert!(p.icon == icons::ERASER, "eraser must use the ERASER icon");
        assert_eq!(p.label, PILL_LABEL_ERASER_KEY);
        assert_eq!(t(p.label), "Eraser");
        assert_eq!(p.size, "32");
        assert_eq!(p.hardness, "100");
        let b = brush_params(false);
        assert_ne!(p.icon, b.icon);
        assert_ne!(p.label, b.label);
        assert_ne!(p.size, b.size);
        assert_ne!(p.hardness, b.hardness);
    }

    #[test]
    fn hex_badge_text_is_uppercase_rgb() {
        assert_eq!(hex_upper([0x11, 0x22, 0x33, 0x80]), "#112233");
        assert_eq!(hex_upper([0xab, 0xcd, 0xef, 255]), "#ABCDEF");
    }

    #[test]
    fn selection_pill_names_the_marquee_shape() {
        assert_eq!(t(PILL_LABEL_SELECT_KEY), "Select");
        assert_eq!(
            super::variants::selection_pill_key(false),
            "tools.options.shapes.rect"
        );
        assert_eq!(
            super::variants::selection_pill_key(true),
            "tools.options.shapes.ellipse"
        );
        assert_eq!(t("tools.options.shapes.rect"), "Rectangle");
        assert_eq!(t("tools.options.shapes.ellipse"), "Ellipse");
    }

    #[test]
    fn crop_bar_resting_state() {
        let p = super::variants::crop_params();
        assert_eq!(p.pill_label, PILL_LABEL_CROP_KEY);
        assert_eq!(t(p.pill_label), "Crop");
        assert_eq!(p.ratio_prefix, "tools.options.aspectRatio");
        assert_eq!(t("tools.options.aspectRatio"), "Aspect Ratio");
        assert_eq!(t(p.ratio_value), "Free", "resting cropMode is 'free'");
        assert_eq!(p.delete_id, "opt-crop-delete");
        assert_eq!(p.delete_label, "Delete");
        assert!(p.delete_checked, "Delete ships checked");
        assert_eq!(p.fill_id, "opt-crop-fill");
        assert_eq!(p.fill_label, "Fill BG");
        assert!(p.fill_checked, "Fill BG ships checked");
        assert_eq!(p.use_bg_label, "Use BG");
        assert_eq!(t(p.cancel_label), "Cancel");
        assert_eq!(t(p.apply_label), "Apply");
    }
}

#[cfg(test)]
mod gradient_preview_tests {
    use super::*;

    fn close(a: Hsla, b: Hsla) -> bool {
        (a.h - b.h).abs() < 1e-4
            && (a.s - b.s).abs() < 1e-4
            && (a.l - b.l).abs() < 1e-4
            && (a.a - b.a).abs() < 1e-4
    }

    #[test]
    fn preview_runs_from_the_live_swatches_not_constants() {
        let fg = [20, 200, 10, 255];
        let bg = [10, 20, 200, 255];
        let (from, to) = gradient_preview(fg, bg, false, false);
        assert!(close(from, crate::palette::hsla(fg)), "start = live FG");
        assert!(close(to, crate::palette::hsla(bg)), "end = live BG");
        assert!(
            !close(from, crate::palette::hsla([225, 90, 23, 255])),
            "a picked FG must replace the default"
        );
        assert!(!close(to, color::WHITE), "a picked BG must replace white");
    }

    #[test]
    fn the_default_swatches_match_the_brand_colors() {
        let (from, to) = gradient_preview([225, 90, 23, 255], [255, 255, 255, 255], false, false);
        assert!(
            close(from, crate::palette::hsla([225, 90, 23, 255])),
            "the default FG swatch is the brand amber"
        );
        assert!(close(to, color::WHITE), "white is the default BG");
    }

    #[test]
    fn fg_to_transparent_ends_at_alpha_zero() {
        let fg = [225, 90, 23, 255];
        let bg = [10, 20, 200, 255];
        let (from, to) = gradient_preview(fg, bg, true, false);
        assert!(close(from, crate::palette::hsla(fg)), "start stays FG");
        assert_eq!(to.a, 0.0, "FG to transparent ends fully transparent");
        assert!(
            close(Hsla { a: to.a, ..from }, to),
            "the transparent stop keeps the FG hue"
        );
        assert!(!close(to, crate::palette::hsla(bg)), "BG must not appear");
    }

    #[test]
    fn reverse_swaps_after_the_transparent_preset() {
        let fg = [225, 90, 23, 255];
        let bg = [10, 20, 200, 255];
        let (from, to) = gradient_preview(fg, bg, false, true);
        assert!(close(from, crate::palette::hsla(bg)), "reversed start = BG");
        assert!(close(to, crate::palette::hsla(fg)), "reversed end = FG");
        // The preset fades FG first and Reverse then swaps, matching Shape.
        let (from, to) = gradient_preview(fg, bg, true, true);
        assert_eq!(from.a, 0.0, "reversed preset starts transparent");
        assert!(
            close(to, crate::palette::hsla(fg)),
            "reversed preset ends at FG"
        );
    }
}

#[cfg(test)]
mod bar_width_tests {
    use super::*;

    #[test]
    fn per_tool_budgets_follow_the_real_viewports() {
        // 1366 px viewport: 781 px bar, 757 px content.
        set_bar_width(781.0);
        assert_eq!(bar_content_width(), 757.0);
        for min in [
            BRUSH_SECONDARY_MIN,
            ERASER_SECONDARY_MIN,
            CROP_INLINE_MIN,
            TEXT_BOX_MIN,
            TEXT_STROKE_MIN,
            PAINT_PRESETS_MIN,
            GRADIENT_SECONDARY_MIN,
        ] {
            assert!(bar_fits(min), "757 px carries the {min} group");
        }
        assert!(!bar_fits(MOVE_MAIN_MIN), "Move's main group waits for 1120");
        assert!(
            !bar_fits(SELECTION_ACTIONS_MIN),
            "Selection's inline actions fold at 757 px so the Select pill fits cleanly"
        );
        assert!(!bar_fits(BRUSH_SLIDER_MIN), "the brush slider needs 820");
        assert!(!bar_fits(ERASER_SLIDER_MIN), "the eraser slider needs 850");
        assert!(!bar_fits(TEXT_STYLE_MIN), "S/TT wait for 830");
        assert!(!bar_fits(CROP_GUIDES_MIN), "Guides wait for 800");
        assert!(!show_group_labels_960(), "group captions need 960");

        // 1536 px viewport: 886 px bar, 862 px content.
        set_bar_width(886.0);
        assert_eq!(bar_content_width(), 862.0);
        for min in [
            SELECTION_ACTIONS_MIN,
            BRUSH_SECONDARY_MIN,
            BRUSH_SLIDER_MIN,
            ERASER_SECONDARY_MIN,
            ERASER_SLIDER_MIN,
            CROP_INLINE_MIN,
            CROP_GUIDES_MIN,
            TEXT_BOX_MIN,
            TEXT_STYLE_MIN,
            TEXT_STROKE_MIN,
            PAINT_PRESETS_MIN,
            GRADIENT_SECONDARY_MIN,
        ] {
            assert!(bar_fits(min), "862 px carries the {min} group");
        }
        assert!(
            !bar_fits(MOVE_MAIN_MIN),
            "Move's inline Align/Flip/Reset folds to More at 862 px so W/H stay whole"
        );
        assert!(!bar_fits(CROP_CLASSIC_MIN), "Classic Crop waits for 960");

        // Wide viewport: 1144 px bar, 1120 px content fits Move's inline group with labels.
        set_bar_width(1144.0);
        assert_eq!(bar_content_width(), 1120.0);
        assert!(bar_fits(MOVE_MAIN_MIN), "1120 px carries Move's main group");
    }
}
