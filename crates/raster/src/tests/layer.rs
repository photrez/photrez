//! Tests for the canonical per-layer buffer.

use crate::layer::PixelLayer;

#[test]
fn all_tiles_covers_full_layer() {
    let w = 512u32;
    let h = 256u32;
    let layer = PixelLayer::new(w, h, vec![0u8; w as usize * h as usize * 4]);
    let tiles = layer.all_tiles();
    // 512/256 = 2 cols x 1 row = 2 tiles of 256x256.
    assert_eq!(tiles.len(), 2);
    let total: usize = tiles.iter().map(|t| t.w * t.h).sum();
    assert_eq!(total, w as usize * h as usize);
    // Every byte of the canonical buffer is represented by exactly one tile.
    let mut cover = vec![0u8; w as usize * h as usize * 4];
    for t in &tiles {
        for row in 0..t.h {
            let dst = ((t.y + row as i64) as usize * w as usize + t.x as usize) * 4;
            let src = row * t.w * 4;
            cover[dst..dst + t.w * 4].copy_from_slice(&t.data[src..src + t.w * 4]);
        }
    }
    assert_eq!(cover, layer.to_row_major());
}
