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

const DIV_H: f32 = 20.0;

const DIV_W: f32 = 1.0;

const ICON_SM: f32 = 12.0;

const ICON_MD: f32 = 14.0;

const ICON_LG: f32 = 16.0;

const TEXT_SM: f32 = 11.0;

const TEXT_XS: f32 = 10.0;

const TEXT_MD: f32 = 12.0;

const TEXT_13: f32 = 13.0;

const FIELD_W_XY: f32 = 62.0;

const FIELD_W_WH: f32 = 70.0;

const FIELD_W_R: f32 = 58.0;

const PAINT_INPUT_W: f32 = 48.0;

const PAINT_INPUT_W_SM: f32 = 44.0;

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
const BRUSH_SLIDER_H: f32 = 14.0;

const STROKE_PILL: f32 = 1.75;
const STROKE_CHECK: f32 = 3.5;
const STROKE_DROPDOWN: f32 = 1.6;
#[allow(dead_code)] // reserved for icon buttons the option bar does not use yet
const STROKE_ICON: f32 = 1.5;

/// The dim caption color is oklch(0.666 0 0), or #A1A1AA.
const ZINC: Hsla = Hsla {
    h: 0.666667,
    s: 0.050279,
    l: 0.649020,
    a: 1.0,
};

/// The Divider helper background is #2D323C.
const DIVIDER_LINE: Hsla = Hsla {
    h: 0.611111,
    s: 0.142857,
    l: 0.205882,
    a: 1.0,
};

/// Inactive button backgrounds.
const FIELD_40: Hsla = Hsla {
    h: color::FIELD.h,
    s: color::FIELD.s,
    l: color::FIELD.l,
    a: 0.40,
};

/// Checkbox hover.
const FIELD_60: Hsla = Hsla {
    h: color::FIELD.h,
    s: color::FIELD.s,
    l: color::FIELD.l,
    a: 0.60,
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

/// The stroke pill's off-state dot is #2A2E37.
const STROKE_DOT: Hsla = Hsla {
    h: 0.615384,
    s: 0.134021,
    l: 0.190196,
    a: 1.0,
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
const PILL_LABEL_BRUSH_KEY: &str = "tools.brush";
const PILL_LABEL_ERASER_KEY: &str = "tools.eraser";
const PILL_LABEL_EYEDROPPER_KEY: &str = "tools.eyedropper";
const PILL_LABEL_GRADIENT_KEY: &str = "tools.gradient";
const PILL_LABEL_SHAPE: &str = "Shape"; // i18n-exempt: not in catalog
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

/// Show align, flip, and reset controls at content widths of 880px or more.
pub(super) fn show_main_controls() -> bool {
    bar_content_width() >= 880.0
}

/// Show overflow below 880px content; exactly 880px stays inline (viewports 1489px and 1555px).
pub(super) fn show_more_dropdown() -> bool {
    bar_content_width() < 880.0
}

/// Show field and Align/Flip captions at 900px or more; exactly 900px stays visible (viewports 1509px and 1575px).
pub(super) fn show_field_labels() -> bool {
    bar_content_width() >= 900.0
}

/// Show selection and group captions at content widths of 960px or more.
pub(super) fn show_group_labels_960() -> bool {
    bar_content_width() >= 960.0
}

/// Show the brush size slider at content widths of 900px or more.
pub(super) fn show_paint_size_slider() -> bool {
    bar_content_width() >= 900.0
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
        .child(row);
    if let Some(trigger) = more {
        bar = bar.child(trigger);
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
        assert_eq!(t(p.label), "Brush Tool");
        assert_eq!(p.size, "20");
        assert_eq!(p.hardness, "80");
    }

    #[test]
    fn brush_params_eraser_branch() {
        let p = brush_params(true);
        assert!(p.icon == icons::ERASER, "eraser must use the ERASER icon");
        assert_eq!(p.label, PILL_LABEL_ERASER_KEY);
        assert_eq!(t(p.label), "Eraser Tool");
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
        assert_eq!(
            super::variants::selection_pill_key(false),
            "tools.rectSelect"
        );
        assert_eq!(
            super::variants::selection_pill_key(true),
            "tools.ellipseSelect"
        );
        assert_eq!(t("tools.ellipseSelect"), "Elliptical Select");
    }

    #[test]
    fn crop_bar_resting_state() {
        let p = super::variants::crop_params();
        assert_eq!(p.pill_label, PILL_LABEL_CROP_KEY);
        assert_eq!(t(p.pill_label), "Crop Tool");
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
    fn container_queries_match_the_pinned_widths() {
        set_bar_width(781.0);
        assert!(!show_main_controls(), "main controls are hidden below 880");
        assert!(show_more_dropdown(), "the overflow button shows below 880");
        assert!(!show_field_labels(), "field labels hide at <= 900");
        assert!(!show_group_labels_960(), "group captions need 960");
        assert!(!show_paint_size_slider(), "the brush slider needs 900");

        set_bar_width(1200.0);
        assert!(show_main_controls());
        assert!(!show_more_dropdown());
        assert!(show_field_labels());
        assert!(show_group_labels_960());
        assert!(show_paint_size_slider());

        set_bar_width(880.0 + 2.0 * BAR_PAD_X);
        assert!(!show_more_dropdown(), "exactly 880 has no overflow button");
        assert!(show_main_controls(), "exactly 880 shows the inline group");

        set_bar_width(900.0 + 2.0 * BAR_PAD_X);
        assert!(show_field_labels(), "exactly 900 shows the captions");
        assert!(show_paint_size_slider(), "exactly 900 shows the slider");

        set_bar_width(885.0);
        assert!(
            !show_main_controls(),
            "the align/flip/reset group hides at an 861 px content box"
        );
        assert!(
            show_more_dropdown(),
            "the overflow button carries the group below 880 content px"
        );
    }
}
