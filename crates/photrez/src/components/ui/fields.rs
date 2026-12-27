use gpui_kit::base::h_flex;
use gpui_kit::prelude::*;
use gpui_kit::{Div, FontWeight, TestSupportExt, div, px};

use crate::tokens::color;

use super::{
    FIELD_H, FONT_UI, INNER_GAP, LABEL_W, PAD_X, RADIUS, ROW_GAP, SLOT_GAP, TEXT_SM, caption,
    value_mono,
};

/// The `NumField` / `EditableNumField` box: 24px tall, vertically centred, a
/// 4px inner gap, a 4px radius, a 1px field border over the field fill, and
/// 6px of horizontal padding.
///
/// The border is [`color::BORDER`] (`#333333`), not [`color::FIELD_BORDER`]
/// (`#383838`), for the reason `crate::tokens` documents at length: the field
/// border resolves to the darker grey, and only a background fill reaches the
/// lighter `#383838`.
///
/// The non-selectable-text affordance is dropped with the rest of the
/// pointer/keyboard states — see the module docs.
pub fn field_chrome(pad_x: f32) -> impl FnOnce(Div) -> Div {
    move |el| {
        el.h(px(FIELD_H))
            .items_center()
            .gap(px(INNER_GAP))
            .rounded(px(RADIUS))
            .border_1()
            .border_color(color::BORDER)
            .bg(color::FIELD)
            .px(px(pad_x))
            // Clip, not spill. An editable field clips its own text at the
            // padding edge; a plain box does not, so a field squeezed narrower
            // than "X 100 px" painted its glyphs straight through the border
            // and on top of the neighbouring field. `min_w(0)` is the other
            // half of the fix: flex items keep their content's intrinsic width
            // as a floor by default, so without it the box declines to narrow
            // at all and clipping alone would not help.
            .min_w(px(0.0))
            .overflow_hidden()
    }
}

// ── NumField ─────────────────────────────────────────────────────────────────

/// A read-only numeric field.
///
/// ```text
/// | label | 800 | px |
/// ```
///
/// Nothing is interactive: no hover style, no focus ring, no editing. It is
/// rendered as a plain flex row.
///
/// There are no per-call-site class or label overrides. Those would only let a
/// caller widen the box or recolour the caption, and callers that widen the
/// box pass their own width anyway — so `width` is a parameter and the caption
/// colour is not.
pub fn num_field(
    label: Option<&str>,
    width: Option<f32>,
    value: &str,
    suffix: Option<&str>,
) -> Div {
    // `None` means "fill the slot I was dropped into", not "width 0".
    //
    // The old code read `None` as `w(px(0.0))` and paired it with
    // `flex_shrink_0()` — a contradiction: `flex-basis: 0` with shrinking
    // switched off and no width to grow from. The box stayed zero-wide and its
    // children spilled out of it. That was the overlap in the Properties
    // panel: Position, Size, Rotation and the percentage rows pass `None`, so
    // all five fields painted their glyphs on top of one another.
    let row = match width {
        Some(w) => h_flex().w(px(w)).flex_none(),
        None => h_flex().flex_1().min_w(px(0.0)),
    };

    let mut inner = h_flex()
        .w_full()
        .h(px(FIELD_H))
        .items_center()
        .gap(px(INNER_GAP))
        .rounded(px(RADIUS))
        .border_1()
        .border_color(color::DIVIDER)
        .bg(color::FIELD.opacity(0.45))
        .px(px(PAD_X))
        .cursor(gpui_kit::CursorStyle::Arrow)
        .min_w(px(0.0))
        .overflow_hidden();

    if let Some(l) = label {
        inner = inner.child(caption(l));
    }
    inner = inner.child(
        div()
            .flex_1()
            .min_w(px(0.0))
            .overflow_hidden()
            .child(value_mono(value).text_color(color::TEXT_DIM)),
    );
    if let Some(s) = suffix {
        inner = inner.child(caption(s));
    }

    row.child(inner)
}

/// The editable sibling: the same box, but it opens a number session on click,
/// shows the live buffer with its caret while that session holds this row, and
/// takes the keyboard focus so typing and Enter commit through the app.
///
/// `editing` is the open session's buffer, matched to this row by the caller. A
/// locked row still comes through here: a disabled field paints
/// the resting pixels of an enabled one, and the opener is what declines.
#[allow(clippy::too_many_arguments)] // geometry, value, session and opener of one box
pub fn live_num_field(
    id: &'static str,
    label: Option<&str>,
    value: &str,
    suffix: Option<&str>,
    editing: Option<&crate::text_edit::TextEditBuffer>,
    focus: Option<gpui_kit::FocusHandle>,
    open: fn(
        &mut crate::app::App,
        &'static str,
        &mut gpui_kit::Window,
        &mut gpui_kit::Context<crate::app::App>,
    ),
    cx: &Context<crate::app::App>,
) -> impl IntoElement + use<> {
    let row = h_flex()
        .id(id)
        .test_support()
        .flex_1()
        .min_w(px(0.0))
        .on_click(
            cx.listener(move |app, event: &gpui_kit::ClickEvent, window, cx| {
                if event.is_keyboard() {
                    return;
                }
                open(app, id, window, cx);
            }),
        );

    let mut inner = h_flex().w_full();
    inner = field_chrome(PAD_X)(inner)
        .cursor(gpui_kit::CursorStyle::IBeam)
        .hover(|style| style.border_color(color::TEXT_DIM));
    // The band lives on the box that paints the fill, so inset stays visible.
    inner = inner.shadow(super::ring_cue(editing.is_some()));
    if let Some(handle) = focus.as_ref() {
        inner = inner
            .track_focus(handle)
            .key_context("NumField")
            .focus_visible(|mut style| {
                style.box_shadow = Some(vec![super::focus_band(color::ACCENT.opacity(0.7))]);
                style
            });
    }

    if let Some(l) = label {
        inner = inner.child(caption(l));
    }
    let value_slot = match editing {
        Some(buffer) => crate::text_edit::inline_text_view(
            crate::text_edit::ActiveTextTarget::NumField(id),
            buffer,
            crate::text_edit::InlineTextStyle {
                font_family: super::FONT_MONO,
                font_size: TEXT_SM,
                font_weight: FontWeight(600.),
                text_color: color::WHITE,
                centered: false,
            },
            cx,
        )
        .into_any_element(),
        None => div()
            .flex_1()
            .min_w(px(0.0))
            .overflow_hidden()
            .child(value_mono(value))
            .into_any_element(),
    };
    inner = inner.child(value_slot);
    if let Some(s) = suffix {
        inner = inner.child(caption(s));
    }

    let row = row.child(inner);
    match focus {
        Some(handle) => super::tabbable_focus(row, &handle).on_key_down(cx.listener(
            move |app, event: &gpui_kit::KeyDownEvent, window, cx| {
                app.num_field_key_in_row(
                    id,
                    event,
                    window,
                    move |app, window, cx| {
                        open(app, id, window, cx);
                    },
                    cx,
                );
            },
        )),
        None => row,
    }
}

// ── PropRow ──────────────────────────────────────────────────────────────────

/// A 50px caption and a content slot beside it.
///
/// ```text
/// | Opacity | [====|======] |
/// ```
///
/// This is the only one of the five that does not itself draw a box: it is
/// the label that every row in a properties panel shares, so its width is
/// fixed and refuses to shrink — two properties that matter, because the slot
/// takes the remaining space and would otherwise squeeze the caption out of
/// shape.
///
/// Takes `impl IntoElement` rather than a concrete child type because the slot
/// is *any* element — whichever control the caller wants: a `Slider`, a
/// [`num_field`], a row of checkboxes.
pub fn prop_row(label: &str, slot: impl IntoElement) -> Div {
    h_flex()
        .items_center()
        .gap(px(ROW_GAP))
        .child(
            div()
                .w(px(LABEL_W))
                .flex_none()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .text_size(px(TEXT_SM))
                .font_family(FONT_UI)
                .font_weight(FontWeight(500.))
                .text_color(color::FIELD_CAPTION)
                .child(label.to_string()),
        )
        .child(
            h_flex()
                .items_center()
                .gap(px(SLOT_GAP))
                .flex_1()
                // The slot takes the remaining space, so it inherits the same
                // intrinsic-min-width trap the fields had: without an explicit
                // floor of 0 it refuses to give back the space its children
                // need, and the row overflows the panel instead of squeezing.
                .min_w(px(0.0))
                .overflow_hidden()
                .child(slot),
        )
}
