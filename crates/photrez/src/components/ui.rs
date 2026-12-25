//! The shared field controls the panels are built on: `NumField`, `PropRow`,
//! `Slider` and `EditableNumField`.

use gpui_kit::base::h_flex;
use gpui_kit::prelude::*;
use gpui_kit::{Div, FontWeight, Hsla, TestSupportExt, div, px};

use crate::tokens::color;

mod fields;
mod slider;

pub use fields::{live_num_field, num_field, prop_row};
pub use slider::slider;

/// 24px tall: every field control, without exception.
const FIELD_H: f32 = 24.0;
const RADIUS: f32 = 4.0;
const INNER_GAP: f32 = 4.0;
const PAD_X: f32 = 6.0;
const LABEL_W: f32 = 50.0;
const ROW_GAP: f32 = 8.0;
const SLOT_GAP: f32 = 6.0;
const ICON_SM: f32 = 12.0;
const TEXT_XS: f32 = 10.0;
const TEXT_SM: f32 = 11.0;

/// Platform monospace face for numeric readouts (one family name per OS).
#[cfg(target_os = "macos")]
pub const FONT_MONO: &str = "Menlo"; // i18n-exempt: technical token
#[cfg(target_os = "windows")]
pub const FONT_MONO: &str = "Consolas"; // i18n-exempt: technical token
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub const FONT_MONO: &str = "DejaVu Sans Mono"; // i18n-exempt: technical token

/// Shared UI face. Keep view labels on this token to avoid mixed font families.
pub const FONT_UI: &str = "Inter"; // i18n-exempt: technical token

/// Menu row height and insets, measured identically by both menu modules.
const MENU_ROW_H: f32 = 28.0;
const MENU_ROW_PX: f32 = 12.0;
const MENU_ROW_GAP: f32 = 24.0;
pub const MENU_ROW_HOVER_FILL: Hsla = Hsla {
    h: 0.0,
    s: 0.0,
    l: 35.0 / 255.0,
    a: 1.0,
};

pub const MENU_ROW_ACTIVE_FILL: Hsla = Hsla {
    h: 0.0,
    s: 0.0,
    l: 44.0 / 255.0,
    a: 1.0,
};

/// Opaque tonal lift above `FIELD` (`37/255`) for secondary buttons on hover.
pub const BUTTON_SECONDARY_HOVER: Hsla = Hsla {
    h: 0.0,
    s: 0.0,
    l: 48.0 / 255.0,
    a: 1.0,
};

/// Opaque tonal deepen below `FIELD` (`37/255`) for secondary buttons on press.
pub const BUTTON_SECONDARY_ACTIVE: Hsla = Hsla {
    h: 0.0,
    s: 0.0,
    l: 30.0 / 255.0,
    a: 1.0,
};

/// Crisp outer border for floating dialogs (one tonal step above `FIELD_BORDER`).
pub const DIALOG_BORDER: Hsla = Hsla {
    h: 0.0,
    s: 0.0,
    l: 66.0 / 255.0,
    a: 1.0,
};

/// One tonal step lighter than a field: the neutral hover for flat controls.
pub const HOVER_FILL: Hsla = Hsla {
    h: 0.0,
    s: 0.0,
    l: 1.0,
    a: 0.08,
};

/// The pressed step above [`HOVER_FILL`].
pub const PRESS_FILL: Hsla = Hsla {
    h: 0.0,
    s: 0.0,
    l: 1.0,
    a: 0.12,
};
const MENU_ROW_TEXT: f32 = 12.0;
const MENU_SHORTCUT_TEXT: f32 = 10.0;

const MENU_SEP_MY: f32 = 4.0;

/// Make a box yield instead of overflowing: min-width 0 plus a clip.
///
/// A flex child's default min-width is its content width, so `overflow_hidden`
/// alone never narrows the box.
pub fn clip<T: gpui_kit::Styled>(el: T) -> T {
    el.min_w(px(0.0)).overflow_hidden()
}

/// Hold the intrinsic width: right for a chevron, shortcut or counter that must
/// stay whole while the text beside it truncates.
pub fn pin<T: gpui_kit::Styled>(el: T) -> T {
    el.flex_none()
}

/// An inset well: a shadow drawn inside the box, so it costs no layout.
pub fn inset_well() -> gpui_kit::BoxShadow {
    gpui_kit::BoxShadow::new(px(0.), px(2.), gpui_kit::hsla(0.0, 0.0, 0.0, 0.05))
        .blur_radius(px(4.))
        .inset()
}

/// Crisp 1px top-edge inner highlight for floating dark-mode overlays.
pub fn top_edge_highlight() -> gpui_kit::BoxShadow {
    gpui_kit::BoxShadow::new(px(0.), px(1.), gpui_kit::hsla(0.0, 0.0, 1.0, 0.05))
        .blur_radius(px(0.))
        .inset()
}

/// The one floating-popover shadow: menus, dropdowns and popovers.
pub fn shadow_popover() -> Vec<gpui_kit::BoxShadow> {
    vec![
        gpui_kit::BoxShadow::new(px(0.), px(8.), gpui_kit::hsla(0.0, 0.0, 0.0, 0.45))
            .blur_radius(px(20.)),
        gpui_kit::BoxShadow::new(px(0.), px(2.), gpui_kit::hsla(0.0, 0.0, 0.0, 0.28))
            .blur_radius(px(6.)),
        top_edge_highlight(),
    ]
}

/// The one modal-dialog shadow, heavier than [`shadow_popover`].
pub fn shadow_dialog() -> Vec<gpui_kit::BoxShadow> {
    vec![
        gpui_kit::BoxShadow::new(px(0.), px(16.), gpui_kit::hsla(0.0, 0.0, 0.0, 0.5))
            .blur_radius(px(40.)),
        gpui_kit::BoxShadow::new(px(0.), px(4.), gpui_kit::hsla(0.0, 0.0, 0.0, 0.3))
            .blur_radius(px(12.)),
        top_edge_highlight(),
    ]
}

/// Shared 14px desktop checkbox square: neutral checked fill keeps routine flags quiet.
pub fn desktop_checkbox_box(checked: bool) -> Div {
    if checked {
        h_flex()
            .size(px(14.0))
            .flex_shrink_0()
            .items_center()
            .justify_center()
            .rounded(px(3.0))
            .bg(color::FIELD_BORDER)
            .child(
                gpui_kit::component::Icon::default()
                    .data(crate::icons::with_stroke(crate::icons::CHECK, 3.5))
                    .size(px(ICON_SM))
                    .text_color(color::TEXT),
            )
    } else {
        h_flex()
            .size(px(14.0))
            .flex_shrink_0()
            .items_center()
            .justify_center()
            .rounded(px(3.0))
            .border_1()
            .border_color(color::FIELD_BORDER)
            .bg(color::FIELD)
    }
}

/// The 28px dialog field well, one step deeper than [`inset_well`].
pub fn field_well() -> gpui_kit::BoxShadow {
    gpui_kit::BoxShadow::new(px(0.), px(1.), gpui_kit::hsla(0.0, 0.0, 0.0, 0.35))
        .blur_radius(px(2.))
        .inset()
}

/// [`field_well`] tinted with the accent, for the locked `Keep proportions` pill.
pub fn accent_well() -> gpui_kit::BoxShadow {
    gpui_kit::BoxShadow::new(px(0.), px(1.), color::ACCENT_15)
        .blur_radius(px(2.))
        .inset()
}

/// A 1px ring painted inside the edge, leaving the content box alone.
///
/// Two inset spreads cannot stack: both bands start at the same edge.
pub fn inset_ring(colour: gpui_kit::Hsla) -> gpui_kit::BoxShadow {
    gpui_kit::BoxShadow::new(px(0.), px(0.), colour)
        .spread_radius(px(1.))
        .inset()
}

/// The same 1px spread without `.inset()`: a halo outside the box. Not
/// interchangeable with [`inset_ring`].
pub fn outset_ring(colour: gpui_kit::Hsla) -> gpui_kit::BoxShadow {
    gpui_kit::BoxShadow::new(px(0.), px(0.), colour).spread_radius(px(1.))
}

/// An inset accent band standing in for the focus outline; the recorded ring
/// is unverified.
pub fn focus_band(colour: gpui_kit::Hsla) -> gpui_kit::BoxShadow {
    gpui_kit::BoxShadow::new(px(0.), px(0.), colour)
        .spread_radius(px(1.5))
        .inset()
}

/// Paint [`focus_band`] while the keyboard points at a tab stop.
pub fn tabbable_focus<E>(field: E, handle: &gpui_kit::FocusHandle) -> E
where
    E: gpui_kit::InteractiveElement + gpui_kit::StatefulInteractiveElement,
{
    field
        .track_focus(handle)
        .focusable()
        .focus_visible(|mut style| {
            style.box_shadow = Some(vec![focus_band(color::ACCENT.opacity(0.7))]);
            style
        })
}

/// The layers a labelled number field carries while it is being edited; the
/// band is inset so a clipping row never slices it.
pub fn ring_cue(active: bool) -> Vec<gpui_kit::BoxShadow> {
    if active {
        vec![inset_ring(color::ACCENT.opacity(0.7))]
    } else {
        Vec::new()
    }
}

/// One popup-menu row: label left, shortcut right, 28px tall.
///
/// `focus_bg` is `Option` because only the context menus carry a captured
/// accent tint.
pub fn menu_row(
    label: &str,
    shortcut: Option<&str>,
    disabled: bool,
    focus_bg: Option<gpui_kit::Hsla>,
) -> Div {
    let mut row = h_flex()
        .w_full()
        .h(px(MENU_ROW_H))
        .items_center()
        .justify_between()
        .gap(px(MENU_ROW_GAP))
        .px(px(MENU_ROW_PX))
        .hover(|style| style.bg(MENU_ROW_HOVER_FILL));
    if let Some(bg) = focus_bg {
        row = row.bg(bg);
    }
    // Whole-row, not label-only: the shortcut must dim with the label.
    if disabled {
        row = row.opacity(0.35);
    }
    // The label yields and the shortcut does not.
    row = row.child(
        text_run(label, MENU_ROW_TEXT, 400., color::TEXT)
            .flex_1()
            .min_w(px(0.0))
            .overflow_hidden()
            .whitespace_nowrap()
            .text_ellipsis(),
    );
    if let Some(keys) = shortcut {
        row = row.child(
            div()
                .flex_none()
                .text_size(px(MENU_SHORTCUT_TEXT))
                .font_family(FONT_UI)
                .text_color(color::TEXT_DIM)
                .child(keys.to_string()),
        );
    }
    row
}

/// The same row with an element id and a click handler, for production menus.
pub fn menu_row_action(
    label: &str,
    shortcut: Option<&str>,
    id: impl Into<gpui_kit::ElementId>,
    listener: impl Fn(&gpui_kit::ClickEvent, &mut gpui_kit::Window, &mut gpui_kit::App) + 'static,
) -> impl IntoElement {
    menu_row(label, shortcut, false, None)
        .id(id)
        .test_support()
        .active(|style| style.bg(MENU_ROW_ACTIVE_FILL))
        .on_click(listener)
}

/// A clickable menu row with a leading check slot for toggle state.
pub fn menu_row_checked(
    label: &str,
    shortcut: Option<&str>,
    checked: bool,
    id: impl Into<gpui_kit::ElementId>,
    listener: impl Fn(&gpui_kit::ClickEvent, &mut gpui_kit::Window, &mut gpui_kit::App) + 'static,
) -> impl IntoElement {
    let check = if checked {
        gpui_kit::component::Icon::default()
            .data(crate::icons::CHECK)
            .size(px(ICON_SM))
            .text_color(color::TEXT)
            .into_any_element()
    } else {
        div().w(px(ICON_SM)).into_any_element()
    };
    h_flex()
        .w_full()
        .h(px(MENU_ROW_H))
        .items_center()
        .gap(px(SLOT_GAP))
        .px(px(MENU_ROW_PX))
        .hover(|style| style.bg(MENU_ROW_HOVER_FILL))
        .id(id)
        .test_support()
        .active(|style| style.bg(MENU_ROW_ACTIVE_FILL))
        .on_click(listener)
        .child(check)
        .child(
            text_run(label, MENU_ROW_TEXT, 400., color::TEXT)
                .flex_1()
                .min_w(px(0.0))
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis(),
        )
        .when_some(shortcut, |row, keys| {
            row.child(
                div()
                    .flex_none()
                    .text_size(px(MENU_SHORTCUT_TEXT))
                    .font_family(FONT_UI)
                    .text_color(color::TEXT_DIM)
                    .child(keys.to_string()),
            )
        })
}

/// A full-bleed 1px separator with a 4px vertical margin.
///
/// It paints `DIVIDER` (#2e2e2e), not `BORDER` (#333333); a scan for #333333
/// reports the separators as missing.
pub fn menu_separator() -> Div {
    div()
        .w_full()
        .my(px(MENU_SEP_MY))
        .border_t(px(1.0))
        .border_color(color::DIVIDER)
}
pub fn text_run(text: &str, size: f32, weight: f32, colour: gpui_kit::Hsla) -> Div {
    div()
        .text_size(px(size))
        .font_family(FONT_UI)
        .font_weight(FontWeight(weight))
        .text_color(colour)
        .child(text.to_string())
}
pub fn caption(text: &str) -> Div {
    div()
        // Captions are fixed prefixes and suffixes, so they must not be the part
        // that gives way when the field narrows.
        .flex_none()
        .text_size(px(TEXT_XS))
        .font_weight(FontWeight(500.))
        .text_color(color::FIELD_CAPTION)
        // `.child()` outlives this call, so the borrowed `&str` is copied.
        .child(text.to_string())
}

/// A numeric field's value run — 11px, semibold, monospace, white.
pub fn value_mono(text: &str) -> Div {
    div()
        .min_w(px(0.0))
        .overflow_hidden()
        .whitespace_nowrap()
        .font_family(FONT_MONO)
        .text_size(px(TEXT_SM))
        .font_weight(FontWeight(600.))
        .text_color(color::WHITE)
        .child(text.to_string())
}

/// Which track treatment a slider paints.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SliderKind {
    /// `default`: a plain trough with an accent fill from the left.
    Default,
    /// The layer-Opacity and brush-Strength sliders: a checkerboard under a
    /// fade to accent.
    Alpha,
    /// `brightness` — black → `color::SLIDER_MID_BRIGHT` → white.
    Brightness,
    /// `contrast` — black → `color::SLIDER_MID_CONTRAST` → white.
    Contrast,
    /// `saturation` — grey → red → yellow → blue.
    Saturation,
    /// `straighten` — centre-origin in accent, like the three above but
    /// without a gradient track.
    Straighten,
    /// `brush-size` — the one slider that is 8px tall, unrounded, and clipped
    /// into a wedge rather than a pill.
    BrushSize,
    /// `brush-hardness` — a fade from accent-at-15% to full accent.
    BrushHardness,
}

#[cfg(test)]
mod tests {

    #[gpui_kit::test]
    fn bundled_ui_font_is_inherited_by_standard_controls(cx: &mut gpui_kit::TestAppContext) {
        cx.update(|cx| {
            crate::init_gpui_host(cx, None);
            crate::app::load_fonts(cx);
            assert_eq!(
                gpui_kit::component::Theme::global(cx).font_family.as_ref(),
                super::FONT_UI
            );
        });
    }

    /// `centre_fill` positions a centre-origin fill: 0% sits at the centre
    /// tick with zero width; positive values fill rightward from the centre;
    /// negative values fill leftward from the centre; and the width is always
    /// `|value| / 2`.
    #[test]
    fn centre_fill_is_signed_and_centred() {
        use super::slider::centre_fill;

        assert_eq!(centre_fill(0.0), (50.0, 0.0));
        assert_eq!(centre_fill(100.0), (50.0, 50.0));
        assert_eq!(centre_fill(-100.0), (0.0, 50.0));
        assert_eq!(centre_fill(50.0), (50.0, 25.0));
        assert_eq!(centre_fill(-50.0), (25.0, 25.0));
    }

    /// The shared field box is exactly 24px tall — the one dimension every
    /// field control restates, captured here as `FIELD_H`.
    #[test]
    fn field_height_is_24px() {
        assert_eq!(super::FIELD_H, 24.0);
    }

    /// The three inset wells are shadow layers, drawn inset, at the fixed
    /// offset, blur and alpha, with no spread. The harness cannot read a painted
    /// shadow, so this pins the values each call site hands to `.shadow(...)`.
    #[test]
    fn inset_wells_are_the_reference_shadow_layers() {
        use gpui_kit::{hsla, px};

        let well = super::inset_well();
        assert!(well.inset, "the 24px well is drawn inside the box");
        assert_eq!((well.offset.x, well.offset.y), (px(0.), px(2.)));
        assert_eq!(well.blur_radius, px(4.));
        assert_eq!(well.spread_radius, px(0.));
        assert_eq!(well.color, hsla(0.0, 0.0, 0.0, 0.05));

        let field = super::field_well();
        assert!(field.inset, "the dialog field well is drawn inside the box");
        assert_eq!((field.offset.x, field.offset.y), (px(0.), px(1.)));
        assert_eq!(field.blur_radius, px(2.));
        assert_eq!(field.color, hsla(0.0, 0.0, 0.0, 0.35));

        let accent = super::accent_well();
        assert!(accent.inset, "the locked pill's glow is drawn inside it");
        assert_eq!((accent.offset.x, accent.offset.y), (px(0.), px(1.)));
        assert_eq!(accent.blur_radius, px(2.));
        assert_eq!(accent.color, crate::tokens::color::ACCENT_15);
    }

    /// The one popover shadow is the spec's two layers, not a per-module guess.
    #[test]
    fn the_popover_shadow_is_the_shared_two_layer_spec() {
        use gpui_kit::{hsla, px};

        let popover = super::shadow_popover();
        assert_eq!(popover.len(), 3);
        assert_eq!(popover[0].color, hsla(0.0, 0.0, 0.0, 0.45));
        assert_eq!(popover[0].blur_radius, px(20.));
        assert_eq!(popover[0].offset.y, px(8.));
        assert!(
            !popover[0].inset,
            "a floating panel's shadow sits outside it"
        );
        assert!(popover[2].inset, "top-edge highlight is inset");
        assert_eq!(popover[2].offset.y, px(1.));

        let dialog = super::shadow_dialog();
        assert_eq!(dialog.len(), 3);
        assert!(
            dialog[0].blur_radius > popover[0].blur_radius,
            "the modal lift is heavier than a popover's"
        );
        assert!(dialog[2].inset, "dialog top-edge highlight is inset");
    }

    /// An inset ring is a 1px spread shadow with no offset or blur, drawn
    /// inside the edge, in the colour it was given.
    #[test]
    fn inset_ring_is_a_one_pixel_inset_spread() {
        use gpui_kit::{hsla, px};

        let tint = hsla(0.08, 0.9, 0.6, 0.4);
        let ring = super::inset_ring(tint);
        assert!(ring.inset);
        assert_eq!((ring.offset.x, ring.offset.y), (px(0.), px(0.)));
        assert_eq!(ring.blur_radius, px(0.));
        assert_eq!(ring.spread_radius, px(1.));
        assert_eq!(ring.color, tint);
    }

    /// The halo is the inset ring's mirror: same 1px spread, no offset or blur,
    /// but drawn outside the box.
    #[test]
    fn outset_ring_is_a_one_pixel_halo_outside_the_box() {
        use gpui_kit::{hsla, px};

        let ring = super::outset_ring(hsla(0.08, 0.9, 0.6, 0.7));
        assert!(!ring.inset, "a plain ring grows outside the box");
        assert_eq!((ring.offset.x, ring.offset.y), (px(0.), px(0.)));
        assert_eq!(ring.blur_radius, px(0.));
        assert_eq!(ring.spread_radius, px(1.));
    }

    /// The focus band is 1.5px wide and drawn inset.
    #[test]
    fn focus_band_is_a_one_and_a_half_pixel_inset_band() {
        use gpui_kit::px;

        let band = super::focus_band(crate::tokens::color::ACCENT);
        assert!(band.inset, "the outline sits inside the edge");
        assert_eq!(band.spread_radius, px(1.5));
        assert_eq!(band.blur_radius, px(0.));
    }

    /// The field cue is the accent at 70% and only exists while the field is edited.
    #[test]
    fn field_cues_are_accent_seventy_and_only_while_active() {
        use crate::tokens::color;

        assert!(
            super::ring_cue(false).is_empty(),
            "an idle field carries no accent layer"
        );

        let ring = &super::ring_cue(true)[0];
        assert_eq!(ring.color, color::ACCENT.opacity(0.7));
        assert!(ring.inset, "the editing band stays inside a clipping row");
    }
}
