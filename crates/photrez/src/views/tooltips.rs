//! The rail tooltip overlay.
//!
//! One component, several labels: the box is the same for every rail button;
//! only the label and the optional shortcut chip differ. Width is never set,
//! it is whatever the label measures plus the chrome around it.
//!
//! # Geometry
//!
//! The 26px height is pinned rather than content-driven: 8px x / 4px y padding
//! plus a border and the 11px label's line box give 26.5 in the recorded
//! design, while GPUI computes its own Inter line box. [`TOOLTIP_H`] keeps the
//! height stable and the content vertically centred. The kbd chip is 15px
//! tall: 9px text on a zero-leading line, 2+2 vertical padding and 1+1 border.
//!
//! # Colours
//!
//! * border, authored as white at 10% -> probes read #333333, the universal
//!   border colour every bordered element resolves to ([`color::BORDER`]).
//! * panel fill -> #1e1e1e interior, [`color::PANEL`].
//! * label, in the plain text colour -> peak ink #cacaca, [`color::TEXT`].
//! * kbd fill, white at 10% -> [`color::WHITE_10`]; kbd text, white at 50% ->
//!   the local `WHITE_50` (no token exists for it); kbd border resolves to
//!   [`color::BORDER`] too.
//! * shadow `0 4px 12px rgba(0,0,0,0.5)` -> one [`BoxShadow`].
//!
//! # No arrow
//!
//! The tooltip is a bare box: four symmetric 4px corners, no notch on any side.
//!
//! # Positioning
//!
//! A GPUI child element has no `position: fixed` and no portal, so
//! `render_live` returns the tooltip as an absolutely positioned element in
//! window coordinates. The caller mounts it late in the tree: GPUI has no
//! `z_index`, and late-in-tree is the only ordering that paints on top.
//!
//! # i18n
//!
//! Labels resolve through `t("tools.move")`, `t("tools.rectSelect")` plus
//! `t("tools.rightClickOptions")`, and `t("tools.foregroundColor")`.

use gpui_kit::base::h_flex;
use gpui_kit::prelude::*;
use gpui_kit::{BoxShadow, Context, Div, Entity, FontWeight, Hsla, div, hsla, px};

use crate::components::ui;
use crate::i18n::t;
use crate::state::{AppState, SelectionShape};
use crate::tokens::color;
use gpui_kit::TestSupportExt;

// ── Geometry ─────────────────────────────────────────────────────────────────

/// The rendered tooltip height, pinned. The recorded box measured 26.5 and
/// GPUI computes its own Inter line box, so the height is stated here.
/// See the module docs.
pub const TOOLTIP_H: f32 = 26.0;

/// Where a rail tooltip sits, measured from the captured frames: the Move
/// button is at (8,54) 36x36 and its tooltip at (50,59).
const RAIL_TIP_X: f32 = 50.0;
const RAIL_TIP_Y: f32 = 59.0;
/// The rail's button pitch, from the measured 54 / 92 / 168 rows.
const RAIL_ROW_PITCH: f32 = 38.0;
/// The tooltip-id prefix the rail buttons publish.
const RAIL_TOOLTIP_PREFIX: &str = "rail-tooltip-";
/// Swatch tooltip x is measured; y derives from the window height (743 at 820).
const SWATCH_TIP_X: f32 = 42.0;
const SWATCH_TIP_FROM_BOTTOM: f32 = 77.0;

/// 8px horizontal padding; label ink starts at crop x=10, i.e. 1 border
/// + 8 padding + the "M" glyph's ~1px side bearing.
const PAD_X: f32 = 8.0;

/// The 4px corner radius: the probe's corner ramp spans ~3px of AA per corner on
/// every crop, consistent with a 4px arc and with nothing larger.
const RADIUS: f32 = 4.0;

/// 6px between the label span and the kbd. The kbd *also* carries
/// its own 4px left margin, so the two together are 10px of floor — transcribed as
/// [`KBD_ML`] on the chip rather than folded into the gap, matching the
/// recorded composition.
const GAP: f32 = 6.0;

/// 11px — the label; no weight was recorded for it, i.e.
/// regular 400, which is also GPUI's default (set explicitly below anyway so
/// the run is self-documenting).
const LABEL_TEXT: f32 = 11.0;

/// The kbd chip's 4px left margin.
const KBD_ML: f32 = 4.0;
/// The kbd chip's horizontal padding.
const KBD_PX: f32 = 2.0;
/// Measured kbd height, border to border: crop rows 7..21 in
/// `tooltip-rail-tool.png` = 9px zero-leading line + 2+2 vertical padding +
/// border (1+1).
const KBD_H: f32 = 15.0;
/// 9px semibold — the shortcut glyph.
const KBD_TEXT: f32 = 9.0;
const KBD_WEIGHT: f32 = 600.0;

// The UI sans stack — Inter, the same face `main.rs` registers and every other
// view uses.

// ── Colours ─────────────────────────────────────────────────────────────────

/// White at 50% on the kbd — no token exists for it (the `WHITE_*` ramp in
/// `tokens.rs` covers 4.5/5/5.5/8/10/20/30/45/80, not 50). Measured: glyphs
/// plateau at #9a9a9a, which is white 50% over the #353535 chip fill — the
/// composite checks out to the integer. Marked for consolidation into
/// `tokens.rs` when a second consumer appears.
const WHITE_50: Hsla = Hsla {
    h: 0.0,
    s: 0.0,
    l: 1.0,
    a: 0.5,
};

/// One layer: no x offset, 4px down, 12px blur, black at 50% — transcribed stop
/// for stop.
fn tooltip_shadow() -> Vec<BoxShadow> {
    vec![BoxShadow::new(px(0.), px(4.), hsla(0., 0., 0., 0.5)).blur_radius(px(12.))]
}

// ── Render ───────────────────────────────────────────────────────────────────

/// The tooltip box: fixed height, label-driven width (no `w()` anywhere —
/// GPUI hugs the content row, which is the recorded auto-width behaviour),
/// 4px corners, the #333333 edge every Photrez border actually paints, panel
/// fill, and the drop shadow.
///
/// A label that stays on one line needs no equivalent: without a width
/// constraint GPUI does not wrap, which is the same reason the recorded rule needs its
/// no-wrap rule in the first place.
pub(crate) fn tooltip(label: &str, shortcut: Option<&str>) -> Div {
    let mut row = h_flex().items_center().gap(px(GAP)).child(label_run(label));
    if let Some(keys) = shortcut {
        row = row.child(kbd(keys));
    }

    h_flex()
        .h(px(TOOLTIP_H))
        .items_center()
        .px(px(PAD_X))
        .rounded(px(RADIUS))
        .border_1()
        .border_color(color::BORDER)
        .bg(color::PANEL)
        .shadow(tooltip_shadow())
        .child(row)
}

/// The live rail tooltip's origin, label and shortcut, from the same measured
/// table the fixture reads. `None` for an id the rail does not publish.
fn live_spec(
    id: &str,
    selection_shape: SelectionShape,
    viewport_height: f32,
) -> Option<(f32, String, Option<&'static str>)> {
    let name = id.strip_prefix(RAIL_TOOLTIP_PREFIX)?;
    if matches!(name, "fg" | "bg" | "swap") {
        let (label, shortcut) = match name {
            "bg" => (t("tools.backgroundColor"), None),
            "swap" => (t("tools.swapColors"), Some("X")),
            _ => (t("tools.foregroundColor"), None),
        };
        return Some((viewport_height - SWATCH_TIP_FROM_BOTTOM, label, shortcut));
    }
    let index = crate::views::tool_rail::tool_index(name)?;
    let (label, shortcut) = if name == "selection" {
        let key = match selection_shape {
            SelectionShape::Rect => "tools.rectSelect",
            SelectionShape::Ellipse => "tools.ellipseSelect",
        };
        (
            format!("{} ({})", t(key), t("tools.rightClickOptions")),
            "M",
        )
    } else {
        let (key, shortcut) = crate::views::tool_rail::tool_tooltip(name)?;
        (t(key).to_string(), shortcut)
    };
    Some((
        RAIL_TIP_Y + RAIL_ROW_PITCH * index as f32,
        label,
        Some(shortcut),
    ))
}

/// The overlay that carries a live rail tooltip. It paints nothing unless a
/// rail button is hovered, and it has to be appended after the shell because
/// GPUI paints in tree order and the tooltip overlaps the canvas.
pub(crate) fn render_live(
    state: &Entity<AppState>,
    window: &gpui_kit::Window,
    cx: &Context<crate::app::App>,
) -> impl IntoElement {
    let (hovered, ready, selection_shape) = {
        let s = state.read(cx);
        (s.tooltip.clone(), tooltip_ready(s, cx), s.selection_shape)
    };
    let Some(id) = hovered.filter(|id| id.starts_with(RAIL_TOOLTIP_PREFIX)) else {
        return div().into_any_element();
    };
    if !ready {
        return div().into_any_element();
    }
    let viewport_height = f32::from(window.viewport_size().height);
    let Some((y, label, shortcut)) = live_spec(&id, selection_shape, viewport_height) else {
        return div().into_any_element();
    };
    let x = if id.contains("-fg") || id.contains("-bg") || id.contains("-swap") {
        SWATCH_TIP_X
    } else {
        RAIL_TIP_X
    };
    tooltip(&label, shortcut)
        .id(id)
        .test_support()
        .absolute()
        .left(px(x))
        .top(px(y))
        .into_any_element()
}

/// Whether the hovered control's tooltip delay has elapsed, read from the
/// executor's clock so tests advance it with the fake timer and production
/// reads real time. The one-shot notify task repaints an idle shell; this
/// check keeps an earlier repaint from showing the tooltip too soon.
pub(crate) fn tooltip_ready(state: &AppState, cx: &Context<crate::app::App>) -> bool {
    let Some(since) = state.tooltip_since else {
        return false;
    };
    let now = cx.background_executor().now();
    if state
        .tooltip_cooldown_until
        .is_some_and(|until| now < until)
    {
        return false;
    }
    now.duration_since(since) >= crate::app::TOOLTIP_DELAY
}

/// The label run — 11px sans in the text colour, carrying the content
/// string. `.child()` copies the `&str` (see `ui.rs` on why the `to_string`
/// is load-bearing).
fn label_run(text: &str) -> Div {
    div()
        .font_family(ui::FONT_UI)
        .text_size(px(LABEL_TEXT))
        .font_weight(FontWeight(400.))
        .text_color(color::TEXT)
        .child(text.to_string())
}

/// The chip as recorded: a 4px left margin, horizontal padding,
/// 2px above and below, 4px corners, white at 10% on the panel, white at 50%
/// text, 9px semibold sans, a 1px light border, uppercased, no line leading.
///
/// Height is pinned to the measured 15px rather than left to the recorded
/// zero-leading line box: GPUI has no line-height control, so the 9px line box
/// is whatever DirectWrite says, and pinning keeps the chip's border rows on
/// crop 7/21 where the probe put them. Uppercasing is a no-op: see module docs.
fn kbd(keys: &str) -> Div {
    h_flex()
        .h(px(KBD_H))
        .flex_shrink_0()
        .items_center()
        .ml(px(KBD_ML))
        .px(px(KBD_PX))
        .rounded(px(RADIUS))
        .border_1()
        .border_color(color::BORDER)
        .bg(color::WHITE_10)
        .text_color(WHITE_50)
        .child(
            div()
                .font_family(ui::FONT_UI)
                .text_size(px(KBD_TEXT))
                .font_weight(FontWeight(KBD_WEIGHT))
                .child(keys.to_string()),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The tooltip's pinned height is 26px (the recorded 26.5, rounded for
    /// GPUI's line-box handling).
    #[test]
    fn tooltip_height_is_pinned() {
        assert!((TOOLTIP_H - 26.0).abs() < 0.001, "TOOLTIP_H = {TOOLTIP_H}");
    }

    /// The kbd chip is 15px tall (border to border), measured from the probe
    /// crop at rows 7..21 in `tooltip-rail-tool.png`.
    #[test]
    fn kbd_height_is_measured() {
        assert!((KBD_H - 15.0).abs() < 0.001, "KBD_H = {KBD_H}");
    }

    /// The kbd text weight is semibold (600), as recorded.
    #[test]
    fn kbd_weight_is_semibold() {
        assert!(
            (KBD_WEIGHT - 600.0).abs() < 0.001,
            "KBD_WEIGHT = {KBD_WEIGHT}"
        );
    }

    /// The label font size is 11px, the recorded size.
    #[test]
    fn label_size_is_eleven() {
        assert!(
            (LABEL_TEXT - 11.0).abs() < 0.001,
            "LABEL_TEXT = {LABEL_TEXT}"
        );
    }
}

#[cfg(test)]
mod swatch_position_tests {
    use super::SWATCH_TIP_FROM_BOTTOM;

    /// The captured 743px tooltip top at the 820px test window stays exact.
    #[test]
    fn swatch_tooltip_derives_from_the_window_height() {
        assert_eq!(820.0 - SWATCH_TIP_FROM_BOTTOM, 743.0);
        assert_eq!(1080.0 - SWATCH_TIP_FROM_BOTTOM, 1003.0);
    }
}
