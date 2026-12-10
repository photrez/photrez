use super::*;

// ── Empty-state card content table ──────────────────────────────────────

#[test]
fn presets_table_has_four_entries() {
    assert_eq!(PRESETS.len(), 4);
    assert_eq!(PRESETS[0].0, "Instagram Post");
    assert_eq!(PRESETS[3].1, "2480 \u{00d7} 3508 px");
    // The multiplication sign is the measured glyph, not a stray '*'.
    assert!(PRESETS.iter().all(|(_l, t, _w, _h)| t.contains("\u{00d7}")));
}

#[test]
fn preset_document_carries_the_tile_label_and_size() {
    // A preset tile names the document after the preset
    // label and creates it at the preset's pixel size.
    assert_eq!(preset_document(0), Some(("Instagram Post", 1080, 1080)));
    assert_eq!(preset_document(1), Some(("Story / Reels", 1080, 1920)));
    assert_eq!(preset_document(2), Some(("Full HD Canvas", 1920, 1080)));
    assert_eq!(preset_document(3), Some(("A4 Print (300 DPI)", 2480, 3508)));
    assert_eq!(preset_document(4), None);
}

#[test]
fn preset_icons_line_up_with_labels() {
    assert_eq!(PRESET_ICONS.len(), PRESETS.len());
    // preset_icon re-strokes each tile icon; the header icon stays at its
    // baked 1.5, so it is not part of the re-stroked tile set.
    for i in 0..PRESET_ICONS.len() {
        let re = preset_icon(i);
        assert!(!re.is_empty(), "tile {i} produced an empty glyph");
    }
}

// ── Geometry invariant: blocks tile the card height exactly ─────────────

#[test]
fn blocks_tile_card_height() {
    // 74 + 64 + 166 + 46 = 350 content; the 352 border box adds the 1px
    // header border implicitly captured by CARD_H in the docs.
    assert!(
        (HEADER_H + ACTIONS_H + PRESETS_H + FOOTER_H - 350.0).abs() < 1e-9,
        "block heights must sum to the 350px content height"
    );
    assert!(
        (HEADER_H + ACTIONS_H + PRESETS_H + FOOTER_H - (CARD_H - 2.0)).abs() < 1e-9
            || (HEADER_H + ACTIONS_H + PRESETS_H + FOOTER_H - CARD_H).abs() < 1e-9
    );
}
