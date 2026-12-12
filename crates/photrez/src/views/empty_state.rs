use gpui_kit::prelude::*;
use gpui_kit::{div, px};

use crate::icons;
use crate::tokens::color;

/// 520px max width inside the measured 781px content column.
const CARD_W: f32 = 520.0;

/// The 350px content plus two 1px borders measures 352px overall.
const CARD_H: f32 = 352.0;

/// The 520px card's top border spans x=7..514, giving a 6px radius.
const CARD_R: f32 = 6.0;

/// 20px padding leaves a 478px content box inside the 518px card.
const PAD_X: f32 = 20.0;

/// 16px + 41px + 16px + 1px border.
const HEADER_H: f32 = 74.0;
const HEADER_PAD_Y: f32 = 16.0;
const HEADER_GAP: f32 = 12.0;
/// 21px title line + 2px margin + 18px description line.
const HEADER_ROW_H: f32 = 41.0;

/// The 36px icon box uses the measured +3px offset; centering would round +2.5px down.
const HEADER_ICON_BOX: f32 = 36.0;
const HEADER_ICON_OFFSET: f32 = 3.0;

/// 14px + 36px + 14px.
const ACTIONS_H: f32 = 64.0;
const ACTIONS_PAD_Y: f32 = 14.0;
const ACTIONS_GAP: f32 = 10.0;

const BUTTON_H: f32 = 36.0;
/// (478px - 10px gap) / 2.
const BUTTON_W: f32 = 234.0;
const BUTTON_GAP: f32 = 8.0;

const BUTTON_ICON: f32 = 16.0;

const HEADER_ICON: f32 = 20.0;

/// 1px border + 14px + 17px + 10px + 51px + 8px + 51px + 14px.
const PRESETS_H: f32 = 166.0;
const PRESETS_PAD_Y: f32 = 14.0;
/// The 11px heading line rounds from 16.5px to 17px; the first tile starts at row 181.
const PRESETS_HEADING_MB: f32 = 10.0;

/// (478px - 8px gap) / 2.
const TILE_W: f32 = 235.0;
/// 2px borders + 16px padding + 18px label + 15px tag.
const TILE_H: f32 = 51.0;
const TILE_PAD: f32 = 8.0;
const TILE_GAP: f32 = 10.0;
/// The 28px icon box is centered in the 33px tile interior (+2.5px).
const TILE_ICON_BOX: f32 = 28.0;
const TILE_ICON: f32 = 14.0;

const PRESET_ROW_GAP: f32 = 8.0;

/// 1px border + 12px + 21px + 12px.
const FOOTER_H: f32 = 46.0;
const FOOTER_PAD_Y: f32 = 12.0;

const KBD_PAD_X: f32 = 6.0;
const KBD_PAD_Y: f32 = 2.0;

/// 4px radius for the card's buttons and tiles.
const R4: f32 = 4.0;
/// 3px radius for icon boxes and the `<kbd>`.
const R3: f32 = 3.0;

const TITLE_TEXT: f32 = 14.0;
const TITLE_LINE_H: f32 = 21.0;

const DESC_TEXT: f32 = 12.0;
const DESC_LINE_H: f32 = 18.0;

const DESC_MT: f32 = 2.0;

const BUTTON_TEXT: f32 = 13.0;

const HEADING_TEXT: f32 = 11.0;
const HEADING_LINE_H: f32 = 17.0;

const TILE_LABEL_TEXT: f32 = 12.0;
const TILE_LABEL_LINE_H: f32 = 18.0;

const TAG_TEXT: f32 = 10.0;
const TAG_LINE_H: f32 = 15.0;

const PROMPT_TEXT: f32 = 11.0;

/// Preset tiles use 1.75px strokes; the header keeps its baked 1.5px stroke.
const STROKE_PRESET: f32 = 1.75;

/// The U+00D7 size separator appears as a distinct glyph in the baseline.
const PRESETS: [(&str, &str, u32, u32); 4] = [
    ("Instagram Post", "1080 \u{00d7} 1080 px", 1080, 1080),
    ("Story / Reels", "1080 \u{00d7} 1920 px", 1080, 1920),
    ("Full HD Canvas", "1920 \u{00d7} 1080 px", 1920, 1080),
    ("A4 Print (300 DPI)", "2480 \u{00d7} 3508 px", 2480, 3508),
];

/// Return the preset name and pixel size, or `None` for an unknown index.
pub(crate) fn preset_document(index: usize) -> Option<(&'static str, u32, u32)> {
    PRESETS
        .get(index)
        .map(|&(label, _tag, width, height)| (label, width, height))
}

const PRESET_ICONS: [&[u8]; 4] = [
    icons::SQUARE,
    icons::SMARTPHONE,
    icons::IMAGE,
    icons::FILE_TEXT,
];

fn preset_icon(index: usize) -> &'static [u8] {
    icons::with_stroke(PRESET_ICONS[index], STROKE_PRESET)
}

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

// Measured card colors use tokens: #1e1e1e, #252525, #333333, and #f28e42; global borders override dividers.
// The 0 12px 32px shadow has about 0.4 edge coverage despite its 0.8 alpha; GPUI falloff differs.
// The 2px drag ring, offset, and shift never arm; hover, focus, motion, and LCD fringes remain gaps.
// No preset label reaches the clipping limit at the measured widths.
mod card;
#[cfg(test)]
mod tests;
