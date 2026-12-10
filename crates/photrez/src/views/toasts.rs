//! The bottom-right toast stack — its host, placement, and the three
//! severities a toast carries.
//!
//! [`render_live`] paints the queue `app::toasts` owns. The geometry below was
//! read back out of the recorded design and drives the live host.
//!
//! # Geometry: the anchor is the bottom-right corner, not the left edge
//!
//! The recorded toast host sits out of the flow, pinned to the window with
//! *both* right and bottom at 1.5rem = 24px, toasts stacked in a column with
//! 8px between them, painted above the shell and letting the mouse pass through
//! to whatever is underneath:
//!
//! ```text
//! single toast   109.609x36.75  @ 1232.390,759.25  (info)
//! single toast   160.766x36.75  @ 1181.234,759.25  (warn)
//! single toast   103.062x36.75  @ 1238.937,759.25  (error)
//! stacked         78.281x126.25 @ 1263.718,669.75
//! ```
//!
//! * **Right inset = 24.** Four different widths end on **1342.0** =
//!   1366 - 24: the right side is what is fixed, and the left edge is wherever
//!   the label's advance puts it. Placing the toast from a left margin would
//!   match exactly one of the four recordings.
//! * **Bottom = 796.** 759.25 + 36.75 = 796, and 669.75 + 126.25 = 796: both
//!   stacks end on the status bar's top edge. It is also 820 - 24, the bottom
//!   inset again. This view anchors with [`RIGHT_INSET`] and [`BOTTOM_INSET`]
//!   from the window's edges.
//!
//! # Width: hugged from the label, never pinned
//!
//! `width = 1 (border) + 16 (padding) + shaped text + 16 + 1`, so the three
//! severities differ only because their labels do. This view hugs rather than
//! pinning a width, because the same Inter file shapes both, and a pinned
//! width would hide a shaping difference behind a correct-looking border.
//!
//! The padding is measured too: the first ink column of each single toast is
//! ~17px from the box edge, i.e. a 1px border plus 16px of padding, with the
//! residual being each glyph's side bearing.
//!
//! # Height: 36.75
//!
//! `1 (border) + 8 (vertical padding) + 18.75 + 8 (vertical padding) + 1 =
//! 36.75`. The line box is 12.5 x 1.5. GPUI's default line box is not 18.75,
//! so [`LINE_H`] is spelled out. Glyph ink corroborates the box: cap tops at
//! row 12 and the baseline at ~22, i.e. the line box occupies element rows
//! 9..27.75 exactly as border + padding + line box says.
//!
//! # The stack gap is 8px, not 4px
//!
//! Measured from the stacked recording's border rows: 3 x 36.75 + 2 x 8 =
//! **126.25** = the recorded stack height, the last toast's bottom on 796.
//! Independently, the host's own gap is 0.5rem = 8px. Two sources, one answer:
//! [`TOAST_GAP`] is 8. A 4px gap would put the stack at 118.25 and every
//! border row off by 8px per toast.
//!
//! Every child of the stack spans the *container's* width, which is the
//! default for a stacked column. `gpui_kit`'s `v_flex()` defaults to
//! `items_center()`, so [`host`] asks for `.items_stretch()` explicitly. The
//! container hugs its widest child.
//!
//! # Severity: three border colours, one pixel
//!
//! Each severity asks for its own border:
//!
//! | severity | border it asks for | named colour | **measured** |
//! |---|---|---|---|
//! | info  | the editor divider | #2e2e2e | #333333 |
//! | warn  | the yellow ramp's 500 step | yellow | #333333 |
//! | error | the editor accent | #F28E42 | #333333 |
//!
//! All three lose to the global border colour that every bordered surface
//! resolves to, which [`color::BORDER`] documents at length. Severity is
//! therefore **invisible in the chrome**: fill, border, radius and text colour
//! are identical across the three, and the label is the only difference.
//! `Severity::border` still spells out the colour each variant asks for, so if
//! that rule is ever scoped the three arms are where the real colours go.
//!
//! Also measured rather than guessed:
//!
//! * fill `#1E1E1E` = [`color::PANEL`], and text peak `#CACACA` =
//!   [`color::TEXT`], the default text colour.
//! * radius 4, from the corner ramp.
//! * **no arrow/notch**: four symmetric 4px corners, nothing pointing at
//!   anything.
//!
//! # Shadow: the large one, and it *is* visible
//!
//! In the stacked recording the 8px gaps are inside the captured element, and
//! the backdrop under a toast measurably darkens: `#1E1E1E -> #1A1A1A` directly
//! under the first toast, and a `#333333` rule showing through gap 2 at
//! `#2E2E2E`, exactly 10% black over it. So both layers of the large shadow are
//! painted (`shadow_lg`), matching `tool_rail.rs`'s treatment of the medium one.
//!
//! # Deliberately omitted — behaviour, not pixels
//!
//! These belong to `app::toasts`, not to the view:
//!
//! * Timed dismissal (3500ms info/warn, 5000ms error) and dismissing a toast
//!   on click: [`render_live`] renders the queue that owns the deadlines.
//! * the FIFO cap of three toasts.
//! * enter/exit transition and the host letting the mouse through — interaction.
//! * the live-region announcement and the status/alert role — accessibility,
//!   not rendering.
//!
//! # Known gaps, specific to this component
//!
//! * **No stacking order.** GPUI has no stacking index, only tree order.
//!   The caller must append the host **late** in the tree (after
//!   `status_bar::render()`, as the last child of the window-sized root), and
//!   [`host`] helps by returning an `absolute().inset(0.)` layer rather than
//!   an in-flow box, so it covers the window without disturbing layout.
//!   Appended early, the dock paints over it.
//! * The bottom-right anchoring assumes that layer's containing block is the
//!   window-sized root, which is the only window-sized box in the tree.
//! * `whitespace_nowrap()` guards the one wrap hazard: in the stack the widest
//!   child is laid out at exactly its own max-content width, so a fractional
//!   rounding could otherwise push it to two lines.
//! * No 6px scrollbar gutter is reserved: this host never scrolls.
//! * Padding is already whole (8/16). The 18.75px line box is *not* whole:
//!   GPUI snaps a half pixel down where whole-pixel rounding would go up, so
//!   the glyphs may land 1px off vertically while the box stays put. First
//!   thing to check if a capture shows the text a row high.

use gpui_kit::base::v_flex;
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, BoxShadow, Div, Hsla, TestSupportExt, div, px};

use crate::components::ui;
use crate::state::{AppState, ToastSeverity};
use crate::tokens::color;

// ── Geometry (rem at a 16px root) ──

/// 1.5rem in from the right. Measured as 1366 - 1342: every one of the four
/// baselines ends at x=1342.0 whatever its width.
pub const RIGHT_INSET: f32 = 24.0;

/// 1.5rem up from the bottom, the *other* 24. Measured as 820 - 796: both
/// stack bottoms land on 796, which is `shell-status-bar`'s top edge.
///
/// Kept separate from [`RIGHT_INSET`] because the two are coincidences of the
/// same number — one insets from the right, the other from the bottom, and if
/// the status bar ever grew, only this one would move.
pub const BOTTOM_INSET: f32 = 24.0;

/// One toast's border-box height: 1 + 8 + 18.75 + 8 + 1.
///
/// `manifest.json` reports 36.75 and its table displays 37; the fractional
/// value is the real one and comes from the 18.75px line box, not from
/// rounding anywhere.
// reason: pub geometry constant - referenced in module docs and unit tests, not
// yet consumed by another module. `allow` rather than `expect` because the test
// build does consume it, which would leave the expectation itself unfulfilled.
#[allow(dead_code)]
pub const TOAST_H: f32 = 36.75;

/// Gap between stacked toasts — see the module docs for why this is 8 and
/// not 4 (three border rows agree on 8).
pub const TOAST_GAP: f32 = 8.0;

/// 1rem of horizontal padding either side, confirmed at 17px from the box edge
/// to the text box (1px border + 16px) by the first ink column of all three
/// single shots.
const PAD_X: f32 = 16.0;

/// 0.5rem of vertical padding top and bottom.
const PAD_Y: f32 = 8.0;

/// The bare 0.25rem corner radius.
const RADIUS: f32 = 4.0;

/// 12.5px — the toast's own font size.
const TEXT_SIZE: f32 = 12.5;

/// Line box for the toast text: 12.5 x 1.5.
///
/// The 1.5 is the line height this text uses, the same way
/// `status_bar.rs` derives its own `LINE_H`. GPUI's default is not that
/// number, and the box height (36.75) hangs off this
/// number, so it has to be exact rather than stylistic.
const LINE_H: f32 = 18.75;

// The baseline's default sans family — Inter, the same family every other
// view uses.

/// Black at 10% — the alpha both large-shadow layers are painted at.
///
/// **Local, marked for consolidation**: this alpha comes from the recorded
/// pixels rather than an editor token, so `tokens::color` has no name for it yet and it is
/// used by exactly one component so far. If a second one asks for a shadow,
/// this belongs next to `BLACK_40`.
const SHADOW_10: Hsla = Hsla {
    h: 0.0,
    s: 0.0,
    l: 0.0,
    a: 0.1,
};

// ── The toast labels ──

/// The three values of `ToastSeverity`, which decides the border
/// and an accessibility role. Only the border reaches pixels.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Severity {
    Info,
    Warn,
    Error,
}

impl Severity {
    /// The border colour this severity asks for, and the one it gets.
    ///
    /// All three arms return [`color::BORDER`] because all three *measured*
    /// #333333: the global border colour outranks every per-severity border
    /// (see `tokens::BORDER` for that argument and
    /// the measured border rows). The arms are kept separate rather than
    /// collapsed to one expression so that the colour each severity names, and
    /// therefore the colour to restore if that global is ever scoped, survives
    /// in the code instead of only in this comment.
    fn border(self) -> Hsla {
        match self {
            // The editor divider border, #2e2e2e by name -> measured #333333.
            Severity::Info => color::BORDER,
            // The yellow ramp's 500 step by name -> measured #333333.
            Severity::Warn => color::BORDER,
            // The editor accent border, #F28E42 by name -> measured #333333.
            Severity::Error => color::BORDER,
        }
    }
}

impl From<ToastSeverity> for Severity {
    fn from(severity: ToastSeverity) -> Self {
        match severity {
            ToastSeverity::Info => Severity::Info,
            ToastSeverity::Warn => Severity::Warn,
            ToastSeverity::Error => Severity::Error,
        }
    }
}

// ── Render ───────────────────────────────────────────────────────────────────

/// The production host: the live queue from [`AppState::toasts`], rendered in
/// the bottom-right stack.
///
/// Rows carry their queue id as the element id (and `test_support`) so mounted
/// tests can address one toast; the recorded status/alert roles have no
/// GPUI surface yet and are not faked.
pub fn render_live(state: &gpui_kit::Entity<AppState>, cx: &Context<crate::app::App>) -> Div {
    let toasts = state.read(cx).toasts.clone();
    let stack: Vec<AnyElement> = toasts
        .into_iter()
        .map(|toast| {
            render_toast(toast.severity.into(), &toast.message)
                .id(format!("toast-{}", toast.id))
                .test_support()
                .into_any_element()
        })
        .collect();
    host(stack)
}

/// The bottom-right stack host.
fn host(stack: Vec<AnyElement>) -> Div {
    // The host pinned to the window's bottom-right 24px insets: a layer over
    // the window, with the stack pushed into its bottom-right corner by flex
    // alignment plus the two insets. `.inset(px(0.))` is the fill pattern
    // `ui::slider` already uses for an absolutely positioned box; alignment is
    // used rather than
    // `.right()/.bottom()` offsets so the stack hugs its own width instead of
    // relying on shrink-to-fit resolving against the right edge.
    div()
        .absolute()
        .inset(px(0.))
        .flex()
        .justify_end()
        .items_end()
        .pr(px(RIGHT_INSET))
        .pb(px(BOTTOM_INSET))
        // The column stack, 8px between rows, stretched across its container:
        // gpui_kit's `v_flex()`
        // defaults to `items_center()`, which would left-align each toast at
        // its own width and break the stacked layout, where every toast shares
        // the container's width (78.281px recorded).
        .child(v_flex().items_stretch().gap(px(TOAST_GAP)).children(stack))
}

/// One toast: a 4px corner radius, a 1px border, 16px of horizontal and 8px of
/// vertical padding, 12.5px text and the large shadow, over the panel fill in
/// the default text colour.
///
/// Width and height are hugged — no `.w()` and no `.h()` — because both are
/// content functions of the label: 109.609/160.766/103.062 wide for the three
/// singles, and the stack's own width is its widest child's. The bottom-right
/// position comes from the parent, so a width that lands a fraction off moves
/// the *left* border only.
fn render_toast(severity: Severity, message: &str) -> Div {
    div()
        // A toast is a single line in all four baselines;
        // in the stack the widest child is laid out at exactly its own
        // max-content width, where a fractional rounding could tip it into a
        // second line. See the module docs.
        .whitespace_nowrap()
        .rounded(px(RADIUS))
        .border_1()
        .border_color(severity.border())
        .bg(color::PANEL)
        .px(px(PAD_X))
        .py(px(PAD_Y))
        .font_family(ui::FONT_UI)
        .text_size(px(TEXT_SIZE))
        .line_height(px(LINE_H))
        .text_color(color::TEXT)
        // The large shadow - the only part of this component that is visible
        // *outside* its own box in the recorded design: in the stack the 8px
        // gaps are inside the element and show the shadow falling on the dock.
        .shadow(shadow_lg())
        .child(message.to_string())
}

/// The theme's large-shadow preset, spelled out as GPUI layers:
///
/// ```text
/// 0 10px 15px -3px rgb(0 0 0 / 0.1),  0 4px 6px -4px rgb(0 0 0 / 0.1)
/// ```
///
/// Same approach as `tool_rail::shadow_md_layers` for the medium shadow: the
/// recorded blur radii passed through unchanged, so the two spellings cannot drift from the
/// theme or from each other. Measured against the baseline at gap 2, where a
/// `#333333` rule of the dock under a toast reads `#2E2E2E` = exactly 10%
/// black over it.
fn shadow_lg() -> Vec<BoxShadow> {
    vec![
        BoxShadow::new(px(0.), px(10.), SHADOW_10)
            .blur_radius(px(15.))
            .spread_radius(px(-3.)),
        BoxShadow::new(px(0.), px(4.), SHADOW_10)
            .blur_radius(px(6.))
            .spread_radius(px(-4.)),
    ]
}

#[cfg(test)]
mod tests;
