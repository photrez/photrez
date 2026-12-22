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

/// One tile's mip computed straight from LOD 0: premultiply every source
/// pixel, average the box, and store straight alpha.
fn mip_reference(tile: &[u8], tw: usize, th: usize, lod: u32) -> Vec<u8> {
    let scale = 1usize << lod;
    let (dw, dh) = (tw.div_ceil(scale), th.div_ceil(scale));
    let mut out = vec![0u8; dw * dh * 4];
    for y in 0..dh {
        for x in 0..dw {
            let mut color = [0u64; 3];
            let mut alpha = 0u64;
            let mut count = 0u64;
            for sy in (y * scale)..((y + 1) * scale).min(th) {
                for sx in (x * scale)..((x + 1) * scale).min(tw) {
                    let at = (sy * tw + sx) * 4;
                    let pixel_alpha = tile[at + 3] as u64;
                    let half = pixel_alpha / 2;
                    for channel in 0..3 {
                        color[channel] += (tile[at + channel] as u64 * pixel_alpha + half) / 255;
                    }
                    alpha += pixel_alpha;
                    count += 1;
                }
            }
            let at = (y * dw + x) * 4;
            out[at + 3] = ((alpha + count / 2) / count) as u8;
            for channel in 0..3 {
                out[at + channel] = (color[channel] * 255 + alpha / 2)
                    .checked_div(alpha)
                    .unwrap_or(0)
                    .min(255) as u8;
            }
        }
    }
    out
}

#[test]
fn prewarming_builds_every_mip_level_across_a_large_grid() {
    let (w, h) = (600u32, 300u32);
    let grid = TileGrid::from_row_major(w, h, &patterned(w, h, 3));
    assert_eq!(grid.mip_bytes(), 0);
    grid.prewarm_mips();
    for ty in 0..grid.tiles_h() {
        for tx in 0..grid.tiles_w() {
            let block = grid.tile_block(tx, ty).expect("patterned tile");
            for lod in 1..=3 {
                assert!(
                    block.mip_initialized(lod),
                    "tile ({tx},{ty}) lod {lod} is warmed"
                );
            }
        }
    }
}

#[test]
fn a_region_prewarm_leaves_other_tiles_cold() {
    let (w, h) = (600u32, 300u32);
    let grid = TileGrid::from_row_major(w, h, &patterned(w, h, 4));
    grid.prewarm_mips_region(0..1, 0..1);
    assert!(grid.tile_block(0, 0).expect("tile").mip_initialized(1));
    assert!(
        !grid.tile_block(1, 0).expect("tile").mip_initialized(1),
        "a tile outside the written region stays lazy"
    );
}

#[test]
fn mip_levels_are_lazy_and_match_the_box_reference() {
    let (w, h) = (300u32, 200u32);
    let bytes = patterned(w, h, 9);
    let grid = TileGrid::from_row_major(w, h, &bytes);
    let canonical = grid.allocated_bytes();
    assert_eq!(grid.mip_bytes(), 0, "no mip is built before a read");
    assert_eq!(grid.mip_width(0), w);
    assert_eq!(grid.mip_width(1), 150);
    assert_eq!(grid.mip_height(1), 100);
    assert_eq!(grid.mip_width(3), 38, "the tile edge rounds up per tile");
    for lod in 1..=3 {
        for ty in 0..grid.tiles_h() {
            for tx in 0..grid.tiles_w() {
                let tile = grid.tile(tx, ty).expect("patterned tile");
                let (tw, th) = grid.tile_dims(tx, ty);
                let mip = grid.tile_lod(tx, ty, lod).expect("mip builds");
                let expected = mip_reference(tile, tw as usize, th as usize, lod);
                assert_eq!(mip.len(), expected.len(), "lod {lod} tile ({tx},{ty})");
                if lod == 1 {
                    assert_eq!(mip, expected, "the first level is an exact box");
                } else {
                    // Each level round-trips through straight alpha, so a
                    // deeper level can differ from a direct box by a few LSB.
                    for (index, (got, want)) in mip.iter().zip(&expected).enumerate() {
                        assert!(
                            got.abs_diff(*want) <= 2,
                            "lod {lod} tile ({tx},{ty}) byte {index}: {got} vs {want}"
                        );
                    }
                }
            }
        }
    }
    assert!(grid.mip_bytes() > 0, "reads populate the mips");
    assert_eq!(
        grid.allocated_bytes(),
        canonical,
        "mips never change the canonical byte count"
    );
}

#[test]
fn mip_row_reads_cross_tile_edges_at_every_level() {
    let (w, h) = (600u32, 300u32);
    let grid = TileGrid::from_row_major(w, h, &patterned(w, h, 5));
    for lod in 0..=3 {
        let (mw, mh) = (grid.mip_width(lod), grid.mip_height(lod));
        let y = mh - 1;
        let mut row = vec![0u8; mw as usize * 4];
        grid.read_row_into_lod(lod, 0, y, mw, &mut row);
        let span = 256u32 >> lod;
        let mut expected = Vec::new();
        for tx in 0..grid.tiles_w() {
            let (tw, th) = grid.tile_dims(tx, y / span);
            let mip_tw = tw.div_ceil(1 << lod) as usize;
            let local_y = ((y % span) as usize).min(th.div_ceil(1 << lod) as usize - 1);
            match grid.tile_lod(tx, y / span, lod) {
                Some(tile) => {
                    let start = (local_y * mip_tw) * 4;
                    expected.extend_from_slice(&tile[start..start + mip_tw * 4]);
                }
                None => expected.extend(std::iter::repeat_n(0u8, mip_tw * 4)),
            }
        }
        assert_eq!(row, expected, "lod {lod} last row");
    }
}

#[test]
fn cow_batch_shares_built_mips_and_invalidates_edited_tiles() {
    let (w, h) = (512u32, 512u32);
    let mut layer = PixelLayer::new(w, h, patterned(w, h, 2));
    let before = layer.grid().clone();
    for ty in 0..before.tiles_h() {
        for tx in 0..before.tiles_w() {
            assert!(before.tile_lod(tx, ty, 1).is_some());
        }
    }
    let built = before.mip_bytes();
    assert!(built > 0);
    layer.cow_batch(
        &[RegionChange::new(0, 0, 16, 16, vec![9u8; 16 * 16 * 4])],
        0,
    );
    let after = &layer.current_state().grid;
    let untouched = before.tile_block(1, 0).expect("tile");
    let untouched_after = after.tile_block(1, 0).expect("tile");
    assert!(Arc::ptr_eq(untouched, untouched_after));
    assert!(untouched_after.mip_initialized(1));
    let edited = after.tile_block(0, 0).expect("edited tile");
    assert!(!edited.mip_initialized(1), "the edit drops stale mips");
    let dropped = before.tile_block(0, 0).expect("tile").mip_bytes();
    assert_eq!(after.mip_bytes(), built - dropped);
}

#[test]
fn a_full_tile_overwrite_replaces_and_a_partial_one_preserves() {
    let (w, h) = (300u32, 300u32);
    let original = patterned(w, h, 4);
    let mut grid = TileGrid::from_row_major(w, h, &original);
    let edge = vec![7u8; 44 * 300 * 4];
    grid.write_region(256, 0, 44, 300, &edge);
    assert_eq!(grid.read_region(256, 0, 44, 300), edge);
    for y in 0..300 {
        for x in 0..256 {
            let at = ((y * 300 + x) * 4) as usize;
            assert_eq!(
                grid.pixel_at(x, y).as_slice(),
                &original[at..at + 4],
                "({x},{y}) outside the written tile"
            );
        }
    }
    // A full-tile write of zeros drops the tile entirely.
    grid.write_region(256, 0, 44, 300, &vec![0u8; 44 * 300 * 4]);
    assert!(grid.tile_block(1, 0).is_none());
    // A partial write keeps every byte outside its rectangle.
    let before = grid.read_region(0, 0, 256, 256);
    grid.write_region(10, 10, 4, 4, &[3u8; 4 * 4 * 4]);
    for (x, y) in [(9, 10), (14, 10), (10, 9), (10, 14)] {
        let expected: [u8; 4] = before[((y * 256 + x) * 4) as usize..][..4]
            .try_into()
            .expect("one pixel");
        assert_eq!(
            grid.pixel_at(x, y),
            expected,
            "({x},{y}) is outside the write"
        );
    }
    assert_eq!(grid.pixel_at(10, 10), [3, 3, 3, 3]);
}

#[test]
fn tile_grid_and_block_stay_send_and_sync() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<TileGrid>();
    assert_send_sync::<super::grid::TileBlock>();
}
