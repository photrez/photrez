//! The empty workspace: the no-document state, i.e. the "Start a Photrez
//! document" card.
//!
//! [`render_live`] centres the card in the canvas slot and wires each control
//! to the action it advertises.
//!
//! # Where the card sits
//!
//! The card is centred in the content column, not in the window. The column is
//! the space between the tool rail and the right dock, and the slot applies
//! 24px padding around it. `render_live` expresses that with flex centring, so
//! the position follows the live layout and the dock width.
//!
//! # Internal geometry
//!
//! Every block height is measured, and the four of them sum to the card's
//! 350px of content exactly - 74 + 64 + 166 + 46 = 350 - which is the check
//! that the model is right rather than merely plausible:
//!
//! ```text
//! block    height  how it adds up
//! header     74  16 top+bottom padding + 41 row + 16 + 1 bottom border
//! actions    64  14 top+bottom padding + 36 button + 14
//! presets   166  1 top border + 14 + 17 + 10 under-heading margin + 51 + 8 row gap + 51 + 14
//! footer     46  1 top border + 12 top+bottom padding + 21 + 12
//! ```
//!
//! The 41 and the 51 are content heights that come out of line boxes:
//!
//! * header 41 = 21 (a 14px h2 line) + 2 (the title's 2px top margin) + 18 (a 12px p line).
//!   The icon box is 36 in a 41 row, i.e. centred at +2.5, and the recorded design
//!   puts it at **+3**, so [`HEADER_ICON_OFFSET`] is a literal.
//! * tile 51 = 2 borders + 16 (8px padding top and bottom) + 18 (a 12px label) + 15
//!   (a 10px tag). Its 28px icon box is centred in the inner 33, i.e. +2.5, which
//!   GPUI rounds the same way the design does, so it is left to `items_center`.
//!
//! A line-height of 1.5 is what makes 21 / 18 / 15 integers at all; the one
//! exception is the 11px heading's 16.5, spent as **17**, which is why
//! [`HEADING_LINE_H`] is 17 and the first tile lands where it does.
//!
//! Columns: 20px of horizontal padding either side of the 518px content box, so
//! 478 of usable width. The actions grid has a 10px gap -> 234 + 234; the
//! presets grid an 8px gap -> 235 + 235. Both are stated rather than flexed,
//! because the measured numbers are exact.
//!
//! # Colours
//!
//! Every value is a [`crate::tokens::color`] constant; none is a literal. The
//! three the design pins hardest:
//!
//! | what | measured | token |
//! |---|---|---|
//! | card / tiles' icon-box fill | `#1e1e1e` | [`color::PANEL`] |
//! | field, buttons, tiles, kbd | `#252525` | [`color::FIELD`] |
//! | **every** border in the card | `#333333` | [`color::BORDER`] |
//!
//! The third is not a translation of the divider token. `tokens.rs` documents
//! why: a global border colour outranks every per-element border the card asks
//! for, so all nine rules here paint `#333333`.
//!
//! The accent button is the only saturated fill in the card: `#f28e42` =
//! [`color::ACCENT`], edge to edge across 234x36 with a 4px radius.
//!
//! # Not expressible here
//!
//! * **The drop shadow is close but not the same curve.** The recorded spec
//!   `0 12px 32px rgba(0,0,0,0.8)` is transcribed as a `BoxShadow` with the same
//!   offset and blur radius, but the recorded coverage at the box edge is about
//!   0.4, not the 0.8 the alpha says: a blurred shadow whose rect is offset and
//!   finite never reaches full coverage at its own edge. GPUI's falloff will
//!   differ again.
//! * **The drag-highlight state never arms.** The drag-over branch adds a 2px
//!   accent ring, a 2px ring offset and a 2px upward shift, and swaps the
//!   header icon's fill to the accent; the ring and the shift are gaps. The
//!   resting branch is what is drawn.
//! * **Motion and interaction states** (transform/box-shadow/colour
//!   transitions, hover and focused variants) are not painted, rather than
//!   being fixed into the resting image.
//! * **Clipped-with-ellipsis preset labels** need clipping, an ellipsis and no
//!   wrapping at once. Nothing clips at these widths, so this view uses
//!   `whitespace_nowrap()` and lets GPUI size the run.
//! * **Text rasterisation.** ClearType subpixel fringes and the recorded
//!   font-smoothing hint are the rasteriser's own output; GPUI cannot produce
//!   the measured LCD colour splits.
//!
//! # Interaction with other modules
//!
//! The card has no analogue in [`crate::components::ui`] (those are the
//! primitive controls). The one helper worth hoisting later is `text_line` - a
//! text run pinned to an explicit line-box height - which other modules
//! re-implement inline; it is left local, as they are.

use gpui_kit::prelude::*;
use gpui_kit::{div, px};

use crate::icons;
use crate::tokens::color;

// ── Card ─────────────────────────────────────────────────────────────────────

/// A 520px max width on the card section. The content column is 781 wide, so
/// the max width binds long before the column does.
const CARD_W: f32 = 520.0;

/// The section's own height. 351.5 is what the four blocks add up to, and the
/// bordered box that is painted is 352.
const CARD_H: f32 = 352.0;

/// 6px corners on the section. Measured from the corner profile: the top
/// border row runs 7..514 of a 520-wide box, i.e. inset 6 on each side.
const CARD_R: f32 = 6.0;

/// 20px horizontal padding on all four blocks - 20 off the 518px content box, leaving 478.
const PAD_X: f32 = 20.0;

// ── Block heights ────────────────────────────────────────────────────────────

/// 16 + 41 + 16 + a 1px bottom border.
const HEADER_H: f32 = 74.0;
/// 16px vertical padding.
const HEADER_PAD_Y: f32 = 16.0;
/// 12px between the header icon box and its text.
const HEADER_GAP: f32 = 12.0;
/// The header row's height: a 21px h2 line, a 2px title margin, an 18px p line.
const HEADER_ROW_H: f32 = 41.0;

/// The 36px header icon box, and the offset it takes inside the 41px row.
///
/// 36 in 41 centres at +2.5; the baseline's first `#252525` row is crop y=20,
/// which is +3. Written as a literal because GPUI would round it down.
const HEADER_ICON_BOX: f32 = 36.0;
const HEADER_ICON_OFFSET: f32 = 3.0;

/// 14 + 36 + 14.
const ACTIONS_H: f32 = 64.0;
/// 14px vertical padding.
const ACTIONS_PAD_Y: f32 = 14.0;
/// 10px gap on the actions grid.
const ACTIONS_GAP: f32 = 10.0;

/// 36px tall on both buttons.
const BUTTON_H: f32 = 36.0;
/// (478 - 10) / 2.
const BUTTON_W: f32 = 234.0;
/// 8px between a button's icon and its label.
const BUTTON_GAP: f32 = 8.0;

/// 16px on the buttons' icons.
const BUTTON_ICON: f32 = 16.0;

/// 20px - the `image-plus` glyph in the header's icon box.
const HEADER_ICON: f32 = 20.0;

/// 1 + 14 + 17 + 10 + 51 + 8 + 51 + 14.
const PRESETS_H: f32 = 166.0;
/// 14px vertical padding.
const PRESETS_PAD_Y: f32 = 14.0;
/// 10px margin under the "Quick Presets" line.
///
/// Its line box is **17**px, not the 16.5 that `11 x 1.5` suggests: 17 + 10
/// puts the first tile's top border on crop row 181, which is where the scan
/// finds it.
const PRESETS_HEADING_MB: f32 = 10.0;

/// (478 - 8) / 2.
const TILE_W: f32 = 235.0;
/// 2 borders + 16 of 8px padding + 18 + 15.
const TILE_H: f32 = 51.0;
/// 8px padding.
const TILE_PAD: f32 = 8.0;
/// 10px between a tile's icon box and its two text lines.
const TILE_GAP: f32 = 10.0;
/// 28px - the tile's icon box.
const TILE_ICON_BOX: f32 = 28.0;
/// 14px - the glyph inside it.
const TILE_ICON: f32 = 14.0;

/// 8px between the two rows of the presets grid.
const PRESET_ROW_GAP: f32 = 8.0;

/// 1 + 12 + 21 + 12.
const FOOTER_H: f32 = 46.0;
/// 12px vertical padding.
const FOOTER_PAD_Y: f32 = 12.0;

/// 6px horizontal padding on the `<kbd>`.
const KBD_PAD_X: f32 = 6.0;
/// 2px vertical padding on the `<kbd>`.
const KBD_PAD_Y: f32 = 2.0;

// ── Radii ────────────────────────────────────────────────────────────────────

/// 4px radius: the card's inner buttons and preset tiles.
const R4: f32 = 4.0;
/// 3px radius: a tile's icon box, and the `<kbd>`.
const R3: f32 = 3.0;

// ── Type ─────────────────────────────────────────────────────────────────────

/// The Inter sans font, on every run in the card. 14px semibold - the card title.
const TITLE_TEXT: f32 = 14.0;
const TITLE_LINE_H: f32 = 21.0;

/// 12px - the card's one-line description.
const DESC_TEXT: f32 = 12.0;
const DESC_LINE_H: f32 = 18.0;

/// 2px margin between the title and the description.
const DESC_MT: f32 = 2.0;

/// 13px medium - both action buttons.
const BUTTON_TEXT: f32 = 13.0;

/// 11px semibold - "Quick Presets".
const HEADING_TEXT: f32 = 11.0;
const HEADING_LINE_H: f32 = 17.0;

/// 12px medium - a tile's label.
const TILE_LABEL_TEXT: f32 = 12.0;
const TILE_LABEL_LINE_H: f32 = 18.0;

/// 10px - a tile's size tag, and the `<kbd>`.
const TAG_TEXT: f32 = 10.0;
const TAG_LINE_H: f32 = 15.0;

/// 11px - the drop prompt.
const PROMPT_TEXT: f32 = 11.0;

// ── Icons ────────────────────────────────────────────────────────────────────

/// `strokeWidth` on every icon in the card.
///
/// The recorded stroke widths are 1.5 for the header's `image-plus` and 1.75 to all four
/// others. [`icons::with_stroke`] re-strokes a baked constant on demand, so
/// the two 1.5 call sites use [`icons::IMAGE_PLUS`] directly and the four
/// 1.75 ones go through [`preset_icon`] / the baked `1.75` constants.
const STROKE_PRESET: f32 = 1.75;

/// The quick presets, in display order: label, the size tag
/// under it, and the document size the tile creates. The `x` is U+00D7 and is
/// present in the baseline - the first tile's tag scans as four ink groups at
/// crop x 69..89, 94..98, 103..123, 128..137, and the second is a 5px glyph.
const PRESETS: [(&str, &str, u32, u32); 4] = [
    ("Instagram Post", "1080 \u{00d7} 1080 px", 1080, 1080),
    ("Story / Reels", "1080 \u{00d7} 1920 px", 1080, 1920),
    ("Full HD Canvas", "1920 \u{00d7} 1080 px", 1920, 1080),
    ("A4 Print (300 DPI)", "2480 \u{00d7} 3508 px", 2480, 3508),
];

/// The document a Quick Preset creates: its label as the name and its pixel
/// size. `None` for an index the table does not have.
pub(crate) fn preset_document(index: usize) -> Option<(&'static str, u32, u32)> {
    PRESETS
        .get(index)
        .map(|&(label, _tag, width, height)| (label, width, height))
}

/// The same four entries' `icon` field, in the same order: `square`,
/// `smartphone`, `image`, `file-text`.
///
/// Only `SQUARE` is baked at [`STROKE_PRESET`]; the other three arrive at 1.5
/// or 2 because their primary consumer asked for that, so they are re-stroked
/// rather than edited.
const PRESET_ICONS: [&[u8]; 4] = [
    icons::SQUARE,
    icons::SMARTPHONE,
    icons::IMAGE,
    icons::FILE_TEXT,
];

/// The `<Icon />` for preset `index`, at the width this component asks for.
fn preset_icon(index: usize) -> &'static [u8] {
    icons::with_stroke(PRESET_ICONS[index], STROKE_PRESET)
}

// ── Render ───────────────────────────────────────────────────────────────────

/// The production no-document state: the card, centred in the canvas slot and
/// wired to the actions it advertises.
///
/// The card's slot is a centred, padded cell on the canvas fill, so the card
/// centres in the space the canvas would occupy.
pub fn render_live(cx: &gpui_kit::Context<crate::app::App>) -> impl IntoElement {
    div()
        .id("empty-workspace")
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .flex()
        .items_center()
        .justify_center()
        .p(px(24.0))
        .bg(color::CANVAS)
        .on_drop::<crate::app::cross_doc::LayerDragPayload>(cx.listener(
            |app,
             payload: &crate::app::cross_doc::LayerDragPayload,
             window,
             cx: &mut gpui_kit::Context<crate::app::App>| {
                app.apply_layer_drag(
                    payload,
                    crate::app::cross_doc::LayerDropTarget::NewDocument,
                    window.modifiers().alt,
                    cx,
                );
            },
        ))
        .child(card::card_live(cx))
}

mod card;
#[cfg(test)]
mod tests;
