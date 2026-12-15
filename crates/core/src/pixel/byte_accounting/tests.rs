//! Byte accounting over the sparse tile graph: what the store holds, what it
//! shares between committed states, and what it releases.

use crate::pixel::Document;
use crate::raster::state_node::RegionChange;
use crate::raster::tile::TilePatch;

fn tile(x: i64, y: i64, w: usize, h: usize, fill: u8) -> TilePatch {
    TilePatch {
        x,
        y,
        w,
        h,
        data: vec![fill; w * h * 4],
    }
}

fn open() -> Document {
    Document::new()
}

/// A store with one `w`x`h` layer seeded with `fill`.
fn seeded(w: u32, h: u32, fill: u8) -> (Document, String) {
    let mut reg = Document::new();
    let layer = "acct-layer".to_string();
    reg.add_layer(&layer, w, h, vec![fill; w as usize * h as usize * 4])
        .expect("seed layer");
    (reg, layer)
}

#[test]
fn an_open_but_empty_document_reports_zero() {
    let reg = open();
    let bytes = reg.get_store_bytes();
    assert_eq!(bytes.layer_count, 0);
    assert_eq!(bytes.row_major_bytes, 0);
    assert_eq!(bytes.total_bytes, 0);
    assert_eq!(bytes.owed_anchor_bytes, 0);
    assert_eq!(bytes.owed_anchor_layer_count, 0);
    assert_eq!(bytes.tile_graph.state_count, 0);
    assert_eq!(bytes.tile_graph.tile_count, 0);
}

/// A blank layer costs no pixel bytes: every all-zero tile is dropped at
/// ingest. This is the 768 MiB -> 0 measurement at unit scale.
#[test]
fn a_blank_seeded_layer_holds_no_tile_bytes() {
    let (reg, _layer) = seeded(8192, 8192, 0);
    let bytes = reg.get_store_bytes();
    assert_eq!(bytes.layer_count, 1, "the layer exists");
    assert_eq!(bytes.row_major_bytes, 0, "no row-major mirror");
    assert_eq!(bytes.tile_graph.tile_count, 0, "every tile is blank");
    assert_eq!(bytes.tile_graph.total_bytes, 0);
    assert_eq!(bytes.total_bytes, 0);
    assert_eq!(
        bytes.tile_graph.state_count, 1,
        "the layer's current state is still one state"
    );
}

#[test]
fn a_zero_dimension_layer_reads_zero_bytes() {
    let mut reg = Document::new();
    reg.add_layer("zero-layer", 0, 0, Vec::new())
        .expect("a 0x0 layer with an empty buffer is well formed");
    let bytes = reg.get_store_bytes();
    assert_eq!(bytes.layer_count, 1);
    assert_eq!(bytes.total_bytes, 0);
}

/// A seeded layer with content reports exactly its stored tiles, counted once.
#[test]
fn seeded_content_reports_its_sparse_tiles() {
    let (reg, _layer) = seeded(300, 300, 1);
    let g = reg.get_store_bytes().tile_graph;
    assert_eq!(g.tile_count, 4, "300x300 is 2x2 tiles");
    assert_eq!(
        g.total_bytes,
        256 * 256 * 4 + 256 * 44 * 4 + 44 * 256 * 4 + 44 * 44 * 4,
        "the clipped edge tiles hold exactly 300*300*4 bytes"
    );
    assert_eq!(g.total_bytes, 300 * 300 * 4);
    assert_eq!(g.shared_bytes, 0, "one state shares nothing");
    assert_eq!(g.state_count, 1);
}

/// A 4x4 layer is a single 256px tile: one COW re-tiles it into a fresh
/// allocation, so two states hold two 64-byte tiles and nothing is shared.
#[test]
fn one_copy_on_write_of_the_only_tile_shares_nothing() {
    let (mut reg, layer) = seeded(4, 4, 1);
    reg.apply_pixel_patch(&layer, vec![tile(0, 0, 4, 4, 9)])
        .expect("commit opens a Pixel entry and copy-on-writes the tile");

    let g = reg.get_store_bytes().tile_graph;
    assert_eq!(g.state_count, 2, "the current state and the entry's before");
    assert_eq!(g.tile_count, 2, "the old tile, plus the fresh one");
    assert_eq!(g.total_bytes, 128, "two distinct 64-byte tiles");
    assert_eq!(g.shared_bytes, 0, "one owner per tile");
    assert_eq!(g.private_bytes, 128);
    assert_eq!(g.tile_reference_count, 2, "one stored tile per state");
}

#[test]
fn a_second_commit_retains_the_intermediate_tile() {
    let (mut reg, layer) = seeded(4, 4, 1);
    reg.apply_pixel_patch(&layer, vec![tile(0, 0, 4, 4, 9)])
        .expect("first commit");
    reg.apply_pixel_patch(&layer, vec![tile(0, 0, 4, 4, 7)])
        .expect("second commit");

    let g = reg.get_store_bytes().tile_graph;
    assert_eq!(g.state_count, 3, "s0, s1, s2");
    assert_eq!(g.tile_count, 3, "one tile per state");
    assert_eq!(g.total_bytes, 192, "three distinct 64-byte tiles");
    assert_eq!(g.shared_bytes, 0, "each tile has one owner");
}

/// A COW with no history entry retains only the current state: the superseded
/// state is released, not pinned.
#[test]
fn a_superseded_state_with_no_history_is_released() {
    let (mut reg, layer) = seeded(4, 4, 1);
    reg.get_layer_mut(&layer)
        .expect("layer")
        .cow_batch(&[RegionChange::new(0, 0, 2, 2, vec![1; 2 * 2 * 4])], 1);

    let g = reg.get_store_bytes().tile_graph;
    assert_eq!(g.total_bytes, 64, "only the current state's tile");
    assert_eq!(
        g.state_count, 1,
        "nothing else references the superseded state"
    );
    assert_eq!(g.shared_bytes, 0);
}

/// A commit inside one tile of a 2x2 layer re-tiles only that tile, so the
/// other three keep their identity and are genuinely shared.
#[test]
fn shared_bytes_covers_only_the_untouched_tiles() {
    let (mut reg, layer) = seeded(300, 300, 1);
    reg.apply_pixel_patch(&layer, vec![tile(0, 0, 4, 4, 9)])
        .expect("commit inside the first 256px tile");
    let g = reg.get_store_bytes().tile_graph;
    assert_eq!(g.state_count, 2, "current state plus the entry's before");
    assert_eq!(g.tile_count, 5, "the 4 original tiles plus 1 fresh one");
    assert_eq!(
        g.total_bytes,
        300 * 300 * 4 + 256 * 256 * 4,
        "the layer plus the fresh 256x256 tile"
    );
    assert_eq!(
        g.shared_bytes,
        256 * 44 * 4 + 44 * 256 * 4 + 44 * 44 * 4,
        "only the three untouched tiles"
    );
    assert_eq!(
        g.private_bytes,
        2 * 256 * 256 * 4,
        "the re-tiled 256x256 before and after: one owner each"
    );
    assert_eq!(g.tile_reference_count, 8, "4 tiles in each state");
}

/// A multi-tile commit shares exactly the tiles it did not edit.
#[test]
fn a_multi_tile_commit_shares_only_the_tiles_it_did_not_edit() {
    const TILE_BYTES: u64 = 256 * 256 * 4;
    const GRID: u64 = 4096 / 256;
    const EDITED: u64 = 8;

    let (mut reg, layer) = seeded(4096, 4096, 1);
    let mut patches = Vec::new();
    for ty in 0..4i64 {
        for tx in 0..2i64 {
            patches.push(tile(tx * 256, ty * 256, 256, 256, 9));
        }
    }
    reg.apply_pixel_patch(&layer, patches)
        .expect("commit over 8 of the 256 tiles");

    let g = reg.get_store_bytes().tile_graph;
    let untouched = GRID * GRID - EDITED;
    assert_eq!(g.state_count, 2);
    assert_eq!(g.tile_count, GRID * GRID + EDITED);
    assert_eq!(
        g.total_bytes,
        GRID * GRID * TILE_BYTES + EDITED * TILE_BYTES
    );
    assert_eq!(
        g.shared_bytes,
        untouched * TILE_BYTES,
        "the 248 tiles that kept their identity"
    );
    assert_eq!(
        g.private_bytes,
        EDITED * TILE_BYTES * 2,
        "each edited tile exists before and after, one owner each"
    );
}

/// Undo re-anchors onto a state the stream already holds, so the tile set does
/// not change; there is no mirror to resize either.
#[test]
fn undo_re_anchors_without_changing_the_tile_set() {
    let (mut reg, layer) = seeded(4, 4, 1);
    reg.apply_pixel_patch(&layer, vec![tile(0, 0, 4, 4, 9)])
        .expect("commit");
    let before_undo = reg.get_store_bytes();
    assert_eq!(before_undo.tile_graph.total_bytes, 128);

    reg.undo_pixel().expect("undo restores the before state");
    let after_undo = reg.get_store_bytes();
    assert_eq!(
        after_undo.tile_graph.total_bytes, 128,
        "the redo branch still holds the committed state"
    );
    assert_eq!(after_undo.tile_graph.state_count, 2);
    assert_eq!(after_undo.row_major_bytes, 0, "there is no mirror");
    assert_eq!(
        reg.get_layer(&layer).expect("layer").to_row_major(),
        vec![1u8; 4 * 4 * 4],
        "the canonical layer is the before state"
    );
}

#[test]
fn accounting_is_read_only_and_repeatable() {
    let (mut reg, layer) = seeded(4, 4, 1);
    reg.apply_pixel_patch(&layer, vec![tile(0, 0, 4, 4, 9)])
        .expect("commit");
    let cursor_before = reg.history_cursor();
    let version_before = reg.history_version();
    let epoch_before = reg.get_epoch(&layer).expect("epoch");

    let first = reg.get_store_bytes();
    let second = reg.get_store_bytes();
    assert_eq!(first, second, "two identical read-only calls");
    assert_eq!(reg.history_cursor(), cursor_before);
    assert_eq!(reg.history_version(), version_before);
    assert_eq!(reg.get_epoch(&layer).expect("epoch"), epoch_before);
}

/// Every layer owns its state from ingest, so nothing is ever owed.
#[test]
fn a_seeded_document_owes_no_anchor_bytes() {
    let (reg, _layer) = seeded(512, 512, 1);
    let bytes = reg.get_store_bytes();
    assert_eq!(bytes.owed_anchor_bytes, 0);
    assert_eq!(bytes.owed_anchor_layer_count, 0);
    assert_eq!(
        bytes.tile_graph.total_bytes,
        512 * 512 * 4,
        "the graph exists at ingest"
    );
}

/// The state key is the `Arc<StateNode>` address, so equal tile contents in
/// separate layers stay distinct states.
#[test]
fn equal_state_ids_in_separate_layer_arenas_stay_distinct() {
    let mut reg = Document::new();
    let first = "layer-a".to_string();
    let second = "layer-b".to_string();
    for layer in [&first, &second] {
        reg.add_layer(layer, 1, 1, vec![1, 2, 3, 4])
            .expect("seed 1x1 layer");
    }
    for layer in [&first, &second] {
        reg.apply_pixel_patch(layer, vec![tile(0, 0, 1, 1, 9)])
            .expect("commit to each layer");
    }

    let g = reg.get_store_bytes().tile_graph;
    assert_eq!(g.state_count, 4, "two states per layer");
    assert_eq!(g.tile_count, 4, "one tile per state");
    assert_eq!(g.total_bytes, 16, "4 tiles x 1x1 x 4 bytes");
}

/// Eviction releases the evicted entry's tiles from the accounted graph.
#[test]
fn eviction_releases_the_evicted_tiles() {
    let (mut reg, layer) = seeded(4, 4, 1);
    for fill in 1..=50u8 {
        reg.apply_pixel_patch(&layer, vec![tile(0, 0, 4, 4, fill)])
            .expect("commit within the cap");
    }
    let at_n = reg.get_store_bytes().tile_graph;
    assert_eq!(
        at_n.total_bytes,
        51 * 64,
        "50 entries dedup to 51 states (s0..s50)"
    );

    reg.apply_pixel_patch(&layer, vec![tile(0, 0, 4, 4, 50)])
        .expect("first evicting commit");
    let at_n_plus_1 = reg.get_store_bytes().tile_graph;
    assert_eq!(
        at_n_plus_1.total_bytes,
        51 * 64,
        "the evicted s0 is released"
    );

    for fill in 51..60u8 {
        reg.apply_pixel_patch(&layer, vec![tile(0, 0, 4, 4, fill)])
            .expect("evicting commit");
    }
    let at_n_plus_10 = reg.get_store_bytes().tile_graph;
    assert_eq!(
        at_n_plus_10.total_bytes,
        51 * 64,
        "the accounted bytes plateau at the history cap"
    );
}

/// Measurement probe, marked `#[ignore]`, so the 8K blank footprint receipt is
/// reproducible from the repo:
///   `cargo test -p photrez-core measure_blank_8k_store -- --ignored --nocapture`
#[test]
#[ignore]
fn measure_blank_8k_store() {
    let (reg, _layer) = seeded(8192, 8192, 0);
    let bytes = reg.get_store_bytes();
    eprintln!(
        "[blank-8k] row_major={} tile_graph={} tile_count={} total={}",
        bytes.row_major_bytes,
        bytes.tile_graph.total_bytes,
        bytes.tile_graph.tile_count,
        bytes.total_bytes
    );
    assert_eq!(bytes.total_bytes, 0);
}

/// Mip levels are derived display bytes: reading them never changes the
/// canonical tile graph the accounting reports.
#[test]
fn built_mips_do_not_change_the_accounted_bytes() {
    let (reg, layer) = seeded(300, 300, 1);
    let before = reg.get_store_bytes();
    let grid = reg.get_layer(&layer).expect("layer").grid();
    for lod in 1..=3 {
        for ty in 0..grid.tiles_h() {
            for tx in 0..grid.tiles_w() {
                assert!(grid.tile_lod(tx, ty, lod).is_some());
            }
        }
    }
    assert!(grid.mip_bytes() > 0, "the reads built mips");
    assert_eq!(
        reg.get_store_bytes(),
        before,
        "mips are not canonical bytes"
    );
}
