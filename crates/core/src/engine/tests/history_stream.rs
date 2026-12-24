use super::*;
use crate::engine::DocumentCore;
use crate::raster::state_node::{StateNode, TileGrid};
use std::sync::Arc;

fn env(cmd: Command) -> (Command, Option<DocumentVersion>) {
    (cmd, None)
}
fn env_ev(cmd: Command, ev: u64) -> (Command, Option<DocumentVersion>) {
    (cmd, Some(ev))
}

/// Test helper: build a 1x1 `Arc<StateNode>` for the single-tile pixel
/// history tests. The payload value `v` fills the single RGBA pixel.
fn sn(v: u8) -> Arc<StateNode> {
    let w = 1u32;
    let h = 1u32;
    let data = vec![v; (w * h * 4) as usize];
    Arc::new(StateNode::new(TileGrid::from_row_major(w, h, &data), 0))
}

#[test]
fn native_append_records_seq_and_cursor_advances() {
    let mut eng = DocumentCore::new();
    eng.apply(env(Command::AddLayer {
        id: "A-id".to_string(),
        name: "A".into(),
        width: 100.0,
        height: 100.0,
        index: 0,
        x: None,
        y: None,
        layer_type: None,
        shape_params: None,
        text_data: None,
    }))
    .unwrap();
    eng.apply(env(Command::AddLayer {
        id: "B-id".to_string(),
        name: "B".into(),
        width: 100.0,
        height: 100.0,
        index: 0,
        x: None,
        y: None,
        layer_type: None,
        shape_params: None,
        text_data: None,
    }))
    .unwrap();
    let q = eng.history_query();
    assert_eq!(q.cursor, 2);
    assert_eq!(q.entries.len(), 2);
    assert_eq!(q.entries[0].seq, 1);
    assert_eq!(q.entries[1].seq, 2); // seq uniqueness/monotonicity
}

#[test]
fn cursor_walks_back_and_forward_with_native_payload() {
    let mut eng = DocumentCore::new();
    eng.apply(env(Command::AddLayer {
        id: "A-id".to_string(),
        name: "A".into(),
        width: 100.0,
        height: 100.0,
        index: 0,
        x: None,
        y: None,
        layer_type: None,
        shape_params: None,
        text_data: None,
    }))
    .unwrap();
    let dv_after_add = eng.version();
    eng.apply(env(Command::Undo)).unwrap();
    assert_eq!(eng.history_query().cursor, 0);
    assert_eq!(eng.version(), dv_after_add + 1); // undo is itself a transition
    eng.apply(env(Command::Redo)).unwrap();
    assert_eq!(eng.history_query().cursor, 1);
    assert_eq!(eng.layers().len(), 1, "redo restores the added layer");
    assert_eq!(eng.layers()[0].id, "A-id");
}

#[test]
fn document_version_independent_from_cursor_on_noop_undo() {
    let mut eng = DocumentCore::new();
    let v0 = eng.version(); // cursor already 0
    let r = eng.apply(env(Command::Undo)).unwrap();
    assert_eq!(eng.history_query().cursor, 0); // cursor unchanged
    assert_eq!(r.document_version, v0 + 1); // DV advanced anyway
}

#[test]
fn redo_region_truncated_by_new_forward_command() {
    let mut eng = DocumentCore::new();
    eng.apply(env(Command::AddLayer {
        id: "A-id".to_string(),
        name: "A".into(),
        width: 100.0,
        height: 100.0,
        index: 0,
        x: None,
        y: None,
        layer_type: None,
        shape_params: None,
        text_data: None,
    }))
    .unwrap();
    eng.apply(env(Command::Undo)).unwrap(); // cursor=0
    eng.apply(env(Command::AddLayer {
        id: "B-id".to_string(),
        name: "B".into(),
        width: 100.0,
        height: 100.0,
        index: 0,
        x: None,
        y: None,
        layer_type: None,
        shape_params: None,
        text_data: None,
    }))
    .unwrap(); // truncates forward
    let q = eng.history_query();
    assert_eq!(q.cursor, 1);
    assert_eq!(q.entries.len(), 1);
    assert_eq!(q.entries[0].label, "Add Layer");
    assert_eq!(q.entries[0].seq, 2); // seq NOT reused (next_seq monotonic)
    eng.apply(env(Command::Redo)).unwrap();
    assert_eq!(eng.layers().len(), 1, "nothing to redo");
}

#[test]
fn stale_expected_version_still_rejected_on_stream_path() {
    let mut eng = DocumentCore::new();
    eng.apply(env(Command::AddLayer {
        id: "A-id".to_string(),
        name: "A".into(),
        width: 100.0,
        height: 100.0,
        index: 0,
        x: None,
        y: None,
        layer_type: None,
        shape_params: None,
        text_data: None,
    }))
    .unwrap();
    let err = eng
        .apply(env_ev(
            Command::TransformLayer {
                id: "x".into(),
                transform: TransformPatch {
                    x: 1.0,
                    y: 0.0,
                    scale_x: 1.0,
                    scale_y: 1.0,
                    rotation: 0.0,
                    flip_h: None,
                    flip_v: None,
                },
            },
            999,
        ))
        .unwrap_err();
    assert_eq!(err.code, "E_VERSION_MISMATCH");
}

// Eviction: the pixel-only stream is bounded to `max_depth` (50)
// entries. FIFO eviction of the oldest entry; cursor tracks the retained
// stream; seq/version stay monotonic; canonical pixels are never touched.
#[test]
fn pixel_history_eviction_bounds_at_50() {
    let mut e = DocumentCore::new();

    // case 1: single entry
    e.apply_pixel_patch("L", sn(0), sn(1));
    assert_eq!(e.entries.len(), 1);
    assert_eq!(e.cursor(), 1);
    assert_eq!(e.version(), 1);

    // case 2: 50 entries, all retained
    for i in 2..=50 {
        e.apply_pixel_patch("L", sn(i - 1), sn(i));
    }
    assert_eq!(e.entries.len(), 50);
    assert_eq!(e.cursor(), 50);
    assert_eq!(e.version(), 50);
    let seqs: Vec<u64> = e.entries.iter().map(|x| x.seq).collect();
    assert!(seqs.windows(2).all(|w| w[0] < w[1]), "seq monotonic");

    // case 3: 51st entry evicts the oldest (seq 1); stream stays bounded
    e.apply_pixel_patch("L", sn(50), sn(51));
    assert_eq!(e.entries.len(), 50, "bounded at 50");
    assert_eq!(e.cursor(), 50, "cursor tracks retained stream");
    assert_eq!(e.version(), 51, "version monotonic");
    assert_eq!(e.entries[0].seq, 2, "oldest entry (seq 1) evicted");
    // retained payloads are intact (not corrupted by eviction)
    match &e.entries[49].payload {
        EntryPayload::Pixel { before, after, .. } => {
            assert_eq!(state_node_touched_patches(after, before)[0].data[0], 51)
        }
        _ => panic!("expected Pixel payload"),
    }

    // case 4: undo after eviction
    let (layer, tiles, _node) = e.undo_pixel().unwrap();
    assert_eq!(layer, Some("L".to_string()));
    assert_eq!(tiles.unwrap()[0].data[0], 50);
    assert_eq!(e.cursor(), 49);
    assert_eq!(e.version(), 52);

    // case 5: redo after eviction
    let (_, tiles, _node) = e.redo_pixel().unwrap();
    assert_eq!(tiles.unwrap()[0].data[0], 51);
    assert_eq!(e.cursor(), 50);

    // case 6: undo to the eviction boundary, then a new entry truncates redo
    while e.can_undo() {
        e.undo_pixel().unwrap();
    }
    assert_eq!(e.cursor(), 0);
    let (a, b, c) = e.undo_pixel().unwrap();
    assert!(
        a.is_none() && b.is_none() && c.is_none(),
        "cannot undo past eviction boundary"
    );
    e.apply_pixel_patch("L", sn(1), sn(99));
    assert_eq!(e.cursor(), 1);
    assert!(e.entries.len() <= 50, "still bounded");
}

// History bytes count only the tile blocks a step actually changed. A
// untouched live tile is shared by before/after and costs nothing, so one
// small edit on a large layer cannot evict the whole history.
#[test]
fn history_bytes_ignores_untouched_tiles_of_a_multi_tile_layer() {
    use crate::pixel::Document;

    let (width, height) = (512u32, 256u32);
    let mut pattern = vec![0u8; (width * height * 4) as usize];
    for (index, pixel) in pattern.chunks_mut(4).enumerate() {
        pixel[0] = (index % 251) as u8;
        pixel[3] = 255;
    }
    let mut document = Document::new();
    document
        .add_layer("L", width, height, pattern)
        .expect("layer");
    document
        .write_region("L", 0, 0, 256, 256, vec![9; 256 * 256 * 4])
        .expect("one tile edited");

    // Only the edited tile's before and after blocks are retained. The other
    // tile is untouched and still owned by the live layer.
    let tile_bytes = 256u64 * 256 * 4;
    assert_eq!(document.history_bytes(), 2 * tile_bytes);
    assert!(
        document.approximate_history_bytes() >= document.history_bytes(),
        "the per-entry estimate is an upper bound of the de-duplicated total"
    );

    // A budget above the changed tiles keeps the entry: the untouched tile
    // never made history look bigger than it is.
    document.trim_to_byte_budget(2 * tile_bytes);
    assert_eq!(document.history_bytes(), 2 * tile_bytes);
    assert_eq!(document.history_cursor(), 1);
}

// Causal FIFO: pixel-bearing entries are counted against `max_depth`, and
// eviction always takes the oldest entry, even when it is metadata. A
// metadata step is never skipped over to keep a newer pixel entry.
#[test]
fn pixel_depth_counts_only_pixel_bearing_entries_and_evicts_from_zero() {
    let mut e = DocumentCore::new();
    e.set_max_depth(2);
    e.apply_pixel_patch("L", sn(0), sn(1)); // pixel
    e.apply(env(Command::AddLayer {
        id: "meta-id".to_string(),
        name: "meta".into(),
        width: 4.0,
        height: 4.0,
        index: 0,
        x: None,
        y: None,
        layer_type: None,
        shape_params: None,
        text_data: None,
    }))
    .unwrap(); // metadata
    e.apply_pixel_patch("L", sn(1), sn(2)); // pixel
    assert_eq!(e.entries.len(), 3, "two pixel entries fit the depth");
    e.apply_pixel_patch("L", sn(2), sn(3)); // third pixel evicts the oldest
    assert_eq!(e.entries[0].label, "Add Layer", "the oldest entry survived");
    assert_eq!(
        e.entries.iter().map(|entry| entry.seq).collect::<Vec<_>>(),
        vec![2, 3, 4]
    );
    e.apply_pixel_patch("L", sn(3), sn(4)); // fourth pixel
    assert_eq!(
        e.entries.iter().map(|entry| entry.seq).collect::<Vec<_>>(),
        vec![4, 5],
        "strict FIFO drops the metadata entry before the newer pixels"
    );
    assert_eq!(e.cursor(), 2);
}

// Byte accounting is de-duplicated by tile identity, so a state shared by two
// consecutive entries is not counted twice.
#[test]
fn history_bytes_counts_shared_tiles_once() {
    let mut e = DocumentCore::new();
    let a = sn(1);
    let b = sn(2);
    let c = sn(3);
    e.apply_pixel_patch("L", Arc::clone(&a), Arc::clone(&b));
    e.apply_pixel_patch("L", Arc::clone(&b), Arc::clone(&c));
    // Three distinct 1x1 tiles of 4 bytes: a, b, c. Summing each entry's
    // before+after would count b twice and report 16.
    assert_eq!(e.history_bytes(), 12);
}

#[test]
fn trim_to_byte_budget_evicts_the_oldest_entries() {
    let mut e = DocumentCore::new();
    let (a, b, c, d) = (sn(1), sn(2), sn(3), sn(4));
    e.apply_pixel_patch("L", Arc::clone(&a), Arc::clone(&b));
    e.apply_pixel_patch("L", Arc::clone(&b), Arc::clone(&c));
    e.apply_pixel_patch("L", Arc::clone(&c), Arc::clone(&d));
    assert_eq!(e.history_bytes(), 16);
    e.trim_to_byte_budget(8);
    assert_eq!(e.history_bytes(), 8);
    assert_eq!(
        e.entries.iter().map(|entry| entry.seq).collect::<Vec<_>>(),
        vec![3]
    );
    assert_eq!(e.cursor(), 1);
    e.trim_to_byte_budget(0);
    assert!(e.entries.is_empty());
    assert_eq!(e.cursor(), 0);
}

// A byte trim must never remove an applied entry while an unapplied redo
// entry can go instead: the redo's `before` is not the state at the cursor.
#[test]
fn trim_to_byte_budget_drops_redo_before_the_applied_prefix() {
    let mut e = DocumentCore::new();
    let (a, b, c) = (sn(1), sn(2), sn(3));
    e.apply_pixel_patch("L", Arc::clone(&a), Arc::clone(&b));
    e.apply_pixel_patch("L", Arc::clone(&b), Arc::clone(&c));
    assert!(e.undo_pixel().unwrap().2.is_some());
    assert_eq!(e.cursor(), 1);
    e.trim_to_byte_budget(e.history_bytes() - 4);
    assert_eq!(e.entries.len(), 1, "the applied entry survives");
    assert_eq!(e.cursor(), 1);
    assert!(
        e.redo_pixel().unwrap().2.is_none(),
        "the redo tail was dropped, so no superseded state can be restored"
    );
}

// The depth trim follows the same rule and never leaves the cursor past the
// retained stream.
#[test]
fn a_depth_trim_drops_redo_before_the_applied_prefix() {
    let mut e = DocumentCore::new();
    let (a, b, c) = (sn(1), sn(2), sn(3));
    e.apply_pixel_patch("L", Arc::clone(&a), Arc::clone(&b));
    e.apply_pixel_patch("L", Arc::clone(&b), Arc::clone(&c));
    assert!(e.undo_pixel().unwrap().2.is_some());
    assert_eq!(e.cursor(), 1);
    e.set_max_depth(1);
    assert_eq!(e.cursor(), e.entries.len());
    assert!(
        e.redo_pixel().unwrap().2.is_none(),
        "the redo tail was dropped first"
    );
}

#[test]
fn dropping_from_the_front_moves_the_history_floor() {
    let mut e = DocumentCore::new();
    let (a, b) = (sn(1), sn(2));
    e.apply_pixel_patch("L", a, b);
    assert_eq!(e.history_query().floor_seq, None);
    e.trim_to_byte_budget(0);
    assert_eq!(e.history_query().cursor, 0);
    assert_eq!(
        e.history_query().floor_seq,
        Some(1),
        "cursor 0 now sits on the after-state of entry 1"
    );
}

// A layer invalidate that removes a pixel entry BELOW the cursor
// (with a surviving non-pixel entry above) must DECREMENT the cursor, not
// just clamp it. Before the fix the cursor stayed at the pre-removal value,
// mis-marking the surviving metadata entry as "applied" and letting a later
// undo/redo replay a state that was never committed.
#[test]
fn invalidate_layer_mid_cursor_decrements_no_stale_resurrect() {
    let mut e = DocumentCore::new();

    // paint entry at index 0 (cursor 1) -> native metadata op at index 1
    // (cursor 2). A NATIVE non-pixel op is used so Undo moves the cursor
    // directly.
    e.apply_pixel_patch("L", sn(0), sn(1));
    e.apply(env(Command::AddLayer {
        id: "meta-id".to_string(),
        name: "meta".into(),
        width: 100.0,
        height: 100.0,
        index: 0,
        x: None,
        y: None,
        layer_type: None,
        shape_params: None,
        text_data: None,
    }))
    .unwrap();
    assert_eq!(e.cursor(), 2);
    assert_eq!(e.entries.len(), 2);

    // undo the metadata op -> cursor 1; now index 0 (pixel) is applied,
    // index 1 (metadata) is the forward/redo region.
    e.apply(env(Command::Undo)).unwrap();
    assert_eq!(e.cursor(), 1);

    // invalidate the layer: removes the pixel entry at index 0, which is
    // BELOW the old cursor (1) -> cursor must drop to 0 (clamping alone
    // would leave it at 1).
    e.invalidate_layer("L");
    assert_eq!(
        e.cursor(),
        0,
        "removed pixel entry below cursor must decrement the cursor"
    );
    assert_eq!(e.entries.len(), 1, "surviving metadata entry retained");
    assert!(
        matches!(&e.entries[0].payload, EntryPayload::Native { .. }),
        "non-pixel metadata entry survives the invalidate"
    );

    // undo/redo must NOT revert a pixel op the host never applied after the resize.
    let (layer, tiles, _node) = e.undo_pixel().unwrap();
    assert!(
        layer.is_none() && tiles.is_none(),
        "no pixel undo after invalidate"
    );
    let (layer2, tiles2, _node2) = e.redo_pixel().unwrap();
    assert!(
        layer2.is_none() && tiles2.is_none(),
        "no pixel redo after invalidate"
    );
}

#[test]
fn invalidate_layer_strips_native_pixel_deltas_and_preserves_floor_on_redo_entries() {
    use crate::engine::history::PixelDelta;

    let mut e = DocumentCore::new();
    // Redo-only removal at idx 0 (cursor == 0) must not advance history_floor.
    e.apply_pixel_patch("L", sn(0), sn(1));
    assert!(e.undo_pixel().unwrap().2.is_some());
    assert_eq!(e.cursor(), 0);
    e.invalidate_layer("L");
    assert_eq!(e.history_query().floor_seq, None);
    assert!(e.entries.is_empty());

    // Consecutive applied prefix removals advance floor to the last removed seq.
    e.apply_pixel_patch("L", sn(1), sn(2));
    e.apply_pixel_patch("L", sn(2), sn(3));
    let expected_floor = e.entries[1].seq;
    e.apply(env(Command::AddLayer {
        id: "N".to_string(),
        name: "N".into(),
        width: 4.0,
        height: 4.0,
        index: 0,
        x: None,
        y: None,
        layer_type: None,
        shape_params: None,
        text_data: None,
    }))
    .unwrap();
    let native_idx = e.entries.len() - 1;
    e.attach_pixel_deltas(
        native_idx,
        vec![
            PixelDelta {
                layer_id: "L".to_string(),
                before: sn(3),
                after: sn(4),
            },
            PixelDelta {
                layer_id: "OTHER".to_string(),
                before: sn(5),
                after: sn(6),
            },
        ],
    );
    let bytes_before = e.entries[native_idx].memory_cost_bytes;
    e.invalidate_layer("L");
    assert_eq!(e.history_query().floor_seq, Some(expected_floor));
    assert_eq!(e.entries.len(), 1);
    assert_eq!(e.cursor(), 1);
    assert!(e.entries[0].memory_cost_bytes < bytes_before);
    match &e.entries[0].payload {
        EntryPayload::Native { pixel_deltas, .. } => {
            assert_eq!(pixel_deltas.len(), 1);
            assert_eq!(pixel_deltas[0].layer_id, "OTHER");
        }
        other => panic!("expected Native entry, got {other:?}"),
    }
}
