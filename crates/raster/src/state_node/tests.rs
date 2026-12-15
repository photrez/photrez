//! Sparse tile-grid tests: reference bytes, blank normalization, COW identity,
//! and the pixel owner's history sharing.

use super::*;
use crate::layer::PixelLayer;
use crate::reference::{PixelReader, assert_byte_eq};
use std::sync::Arc;

fn patterned(w: u32, h: u32, seed: u8) -> Vec<u8> {
    (0..(w as usize * h as usize * 4))
        .map(|i| (i as u8).wrapping_mul(31).wrapping_add(seed))
        .collect()
}

#[test]
fn blank_8k_grid_holds_no_pixel_bytes() {
    let grid = TileGrid::new(8192, 8192);
    assert_eq!(grid.tile_count(), 0);
    assert_eq!(grid.allocated_bytes(), 0);
    assert_eq!(
        grid.read_region(1024, 2048, 256, 256),
        vec![0u8; 256 * 256 * 4]
    );
}

#[test]
fn all_zero_ingest_normalizes_to_no_tiles() {
    let grid = TileGrid::from_row_major(512, 512, &vec![0u8; 512 * 512 * 4]);
    assert_eq!(grid.tile_count(), 0);
    assert_eq!(grid.allocated_bytes(), 0);
}

#[test]
fn row_major_roundtrip_matches_the_reference_at_edge_sizes() {
    for (w, h) in [(100u32, 100u32), (257, 300), (512, 513), (1, 1)] {
        let bytes = patterned(w, h, 7);
        let grid = TileGrid::from_row_major(w, h, &bytes);
        assert_byte_eq(&grid.to_row_major(), &bytes, &format!("{w}x{h} roundtrip"));
        let reference = PixelReader::new(w, h, bytes);
        for ty in 0..grid.tiles_h() {
            for tx in 0..grid.tiles_w() {
                assert_eq!(
                    grid.read_tile(tx, ty),
                    reference.read_tile(tx, ty),
                    "{w}x{h} tile ({tx},{ty})"
                );
            }
        }
    }
}

#[test]
fn cow_batch_preserves_untouched_tile_identity() {
    let w = 512u32;
    let h = 512u32;
    let mut layer = PixelLayer::new(w, h, patterned(w, h, 1));
    let before_grid = layer.grid().clone();
    let region = RegionChange::new(0, 0, 16, 16, vec![9u8; 16 * 16 * 4]);
    let (before, after) = layer.cow_batch(&[region], 0);

    let untouched_before = before.grid.tile(1, 0).unwrap();
    let untouched_after = after.grid.tile(1, 0).unwrap();
    assert!(Arc::ptr_eq(untouched_before, untouched_after));
    let touched_before = before.grid.tile(0, 0).unwrap();
    let touched_after = after.grid.tile(0, 0).unwrap();
    assert!(!Arc::ptr_eq(touched_before, touched_after));
    assert_eq!(after.grid.read_region(0, 0, 16, 16), vec![9u8; 16 * 16 * 4]);
    assert_eq!(
        after.grid.read_region(16, 0, 240, 256),
        before_grid.read_region(16, 0, 240, 256)
    );
    let current = layer.current_state();
    assert!(Arc::ptr_eq(&current, &after), "owner is the after state");
}

#[test]
fn multi_region_commit_matches_row_major_reference() {
    let w = 512u32;
    let h = 512u32;
    let base = patterned(w, h, 3);
    let mut layer = PixelLayer::new(w, h, base.clone());
    let r1 = RegionChange::new(4, 4, 8, 8, vec![9u8; 8 * 8 * 4]);
    let r2 = RegionChange::new(300, 300, 8, 8, vec![5u8; 8 * 8 * 4]);
    layer.cow_batch(&[r1, r2], 0);

    let mut expected = base;
    for (x, y, rw, rh, value) in [(4u32, 4u32, 8u32, 8u32, 9u8), (300, 300, 8, 8, 5)] {
        let fill = vec![value; (rw * rh * 4) as usize];
        for row in 0..rh {
            let dst = ((y + row) * w + x) as usize * 4;
            let len = (rw * 4) as usize;
            let src = (row * rw * 4) as usize;
            expected[dst..dst + len].copy_from_slice(&fill[src..src + len]);
        }
    }
    assert_byte_eq(&layer.to_row_major(), &expected, "multi-region row bytes");
}

#[test]
fn erasing_a_whole_tile_drops_its_bytes() {
    let w = 512u32;
    let h = 512u32;
    let mut layer = PixelLayer::new(w, h, vec![4u8; (w * h * 4) as usize]);
    assert_eq!(layer.grid().tile_count(), 4);
    layer.cow_batch(
        &[RegionChange::new(0, 0, 256, 256, vec![0u8; 256 * 256 * 4])],
        0,
    );
    assert_eq!(layer.grid().tile_count(), 3, "the erased tile is blank");
    assert_eq!(layer.pixel_at(10, 10), [0, 0, 0, 0]);
    assert_eq!(layer.pixel_at(300, 10), [4, 4, 4, 4]);
}

#[test]
fn read_row_into_crosses_tile_edges() {
    let w = 600u32;
    let h = 300u32;
    let bytes = patterned(w, h, 11);
    let grid = TileGrid::from_row_major(w, h, &bytes);
    let mut row = vec![0u8; 600 * 4];
    grid.read_row_into(0, 299, 600, &mut row);
    assert_byte_eq(&row, &bytes[299 * 600 * 4..300 * 600 * 4], "bottom row");
    let mut inner = vec![0u8; 400 * 4];
    grid.read_row_into(200, 256, 400, &mut inner);
    assert_byte_eq(
        &inner,
        &bytes[(256 * 600 + 200) * 4..(256 * 600 + 600) * 4],
        "crossing row",
    );
}

#[test]
fn pixel_at_clamps_out_of_bounds_to_transparent() {
    let grid = TileGrid::from_row_major(10, 10, &vec![7u8; 10 * 10 * 4]);
    assert_eq!(grid.pixel_at(9, 9), [7, 7, 7, 7]);
    assert_eq!(grid.pixel_at(10, 9), [0, 0, 0, 0]);
    assert_eq!(grid.pixel_at(0, 10), [0, 0, 0, 0]);
}

#[test]
fn delta_patches_emit_a_zero_patch_for_an_erased_tile() {
    let w = 512u32;
    let h = 512u32;
    let mut layer = PixelLayer::new(w, h, vec![2u8; (w * h * 4) as usize]);
    let before = layer.current_state();
    layer.cow_batch(
        &[RegionChange::new(
            256,
            0,
            256,
            256,
            vec![0u8; 256 * 256 * 4],
        )],
        0,
    );
    let after = layer.current_state();
    let patches = after.grid.delta_patches(&before.grid);
    assert_eq!(patches.len(), 1, "one tile changed");
    assert_eq!((patches[0].x, patches[0].y), (256, 0));
    assert!(patches[0].data.iter().all(|&byte| byte == 0));
}

#[test]
fn superseded_state_is_reclaimed_without_history() {
    let mut layer = PixelLayer::new(512, 512, vec![1u8; 512 * 512 * 4]);
    let weak = Arc::downgrade(&layer.current_state());
    let region = RegionChange::new(0, 0, 16, 16, vec![9u8; 16 * 16 * 4]);
    let (before, _after) = layer.cow_batch(&[region], 0);
    assert!(
        weak.upgrade().is_some(),
        "the returned history pair names it"
    );
    drop(before);
    assert!(weak.upgrade().is_none(), "the owner keeps no extra anchor");
}

#[test]
fn arc_refcount_zero_ref_reclaimed() {
    let block: Arc<[u8]> = Arc::from(vec![0u8; 4 * 4 * 4]);
    let weak = Arc::downgrade(&block);
    let clone = block.clone();
    assert_eq!(Arc::strong_count(&block), 2);
    drop(clone);
    assert_eq!(Arc::strong_count(&block), 1);
    drop(block);
    assert!(weak.upgrade().is_none(), "zero-ref reclaimed");
}
