//! Assembly of one coarse mip tile from the LOD 0 tile grid.
//!
//! The tile grid keeps its LOD 0 coordinates at every mip level: a tile at LOD
//! `l` covers `256 >> l` mip pixels. The GPU pool instead stores one `256x256`
//! slice per *coarse* tile, so at LOD `l` one slice gathers `2^l x 2^l` tile
//! mips. An 8K layer fitted at LOD 3 therefore needs `4x4 = 16` slices.

use crate::frame::{FrameSource, LayerDesc};
use crate::lod::mip_dim;
use std::time::Instant;

const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

fn mix(hash: &mut u64, value: u64) {
    *hash ^= value;
    *hash = hash.wrapping_mul(FNV_PRIME);
}

/// Sub-tile geometry of one coarse tile.
#[derive(Clone, Copy)]
pub struct CoarseLayout {
    /// LOD 0 tiles per coarse tile edge (`2^lod`).
    pub factor: u32,
    /// Mip pixels per LOD 0 tile edge (`256 >> lod`).
    pub span: u32,
}

impl CoarseLayout {
    pub fn new(lod: u32) -> Self {
        Self {
            factor: 1 << lod.min(3),
            span: 256 >> lod.min(3),
        }
    }
}

fn for_each_sub_tile(
    layout: CoarseLayout,
    cx: u32,
    cy: u32,
    tiles_x: u32,
    tiles_y: u32,
    mut visit: impl FnMut(u32, u32, u32, u32),
) {
    for sub_y in 0..layout.factor {
        for sub_x in 0..layout.factor {
            let tx = cx * layout.factor + sub_x;
            let ty = cy * layout.factor + sub_y;
            if tx < tiles_x && ty < tiles_y {
                visit(sub_x, sub_y, tx, ty);
            }
        }
    }
}

/// Identity of one coarse tile: every contributing block id at its place.
/// Equal hashes mean the assembled bytes cannot have changed.
pub fn coarse_hash(
    source: &dyn FrameSource,
    layer_index: usize,
    layer: &LayerDesc,
    lod: u32,
    cx: u32,
    cy: u32,
) -> u64 {
    let layout = CoarseLayout::new(lod);
    let tiles_x = layer.width.div_ceil(256);
    let tiles_y = layer.height.div_ceil(256);
    let mut hash = FNV_OFFSET;
    mix(&mut hash, u64::from(lod));
    mix(&mut hash, u64::from(cx));
    mix(&mut hash, u64::from(cy));
    for_each_sub_tile(layout, cx, cy, tiles_x, tiles_y, |sub_x, sub_y, tx, ty| {
        let block = source.tile_block_id(layer_index, tx, ty).unwrap_or(0);
        mix(&mut hash, block);
        mix(&mut hash, u64::from(sub_x) << 32 | u64::from(sub_y));
    });
    hash
}

/// Whether any source tile under one coarse tile owns a block, without
/// assembling mip pixels.
pub fn coarse_has_blocks(
    source: &dyn FrameSource,
    layer_index: usize,
    layer: &LayerDesc,
    lod: u32,
    cx: u32,
    cy: u32,
) -> bool {
    let layout = CoarseLayout::new(lod);
    let tiles_x = layer.width.div_ceil(256);
    let tiles_y = layer.height.div_ceil(256);
    let mut found = false;
    for_each_sub_tile(layout, cx, cy, tiles_x, tiles_y, |_, _, tx, ty| {
        found |= source.tile_block_id(layer_index, tx, ty).is_some();
    });
    found
}

/// One assembled coarse tile.
pub struct CoarseTile {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
    pub hash: u64,
    pub has_content: bool,
    /// False when the caller's deadline expired mid-gather. The mips built so
    /// far stay cached, so the next attempt resumes cheaper.
    pub complete: bool,
}

/// Gather the mips of one coarse tile into a contiguous straight-alpha buffer.
/// `None` when the tile lies outside the layer's mip. `deadline` bounds the
/// gather between sub-tiles; an expired deadline returns a partial tile with
/// `complete == false` and no uploadable bytes.
pub fn assemble(
    source: &dyn FrameSource,
    layer_index: usize,
    layer: &LayerDesc,
    lod: u32,
    cx: u32,
    cy: u32,
    deadline: Option<Instant>,
) -> Option<CoarseTile> {
    let mip_width = mip_dim(layer.width, lod);
    let mip_height = mip_dim(layer.height, lod);
    let left = cx.saturating_mul(256);
    let top = cy.saturating_mul(256);
    if left >= mip_width || top >= mip_height {
        return None;
    }
    let width = (mip_width - left).min(256);
    let height = (mip_height - top).min(256);
    let mut pixels = vec![0u8; width as usize * height as usize * 4];
    let layout = CoarseLayout::new(lod);
    let tiles_x = layer.width.div_ceil(256);
    let tiles_y = layer.height.div_ceil(256);
    let mut has_content = false;
    let mut complete = true;
    for_each_sub_tile(layout, cx, cy, tiles_x, tiles_y, |sub_x, sub_y, tx, ty| {
        if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
            complete = false;
            return;
        }
        let Some(tile) = source.tile(layer_index, lod, tx, ty) else {
            return;
        };
        has_content = true;
        let origin_x = sub_x * layout.span;
        let origin_y = sub_y * layout.span;
        let copy_width = tile.width.min(width.saturating_sub(origin_x));
        if copy_width == 0 {
            return;
        }
        for row in 0..tile.height {
            let target_y = origin_y + row;
            if target_y >= height {
                break;
            }
            let source_start = (row * tile.width * 4) as usize;
            let target_start = ((target_y * width + origin_x) * 4) as usize;
            let length = copy_width as usize * 4;
            if let (Some(source_row), Some(target_row)) = (
                tile.pixels.get(source_start..source_start + length),
                pixels.get_mut(target_start..target_start + length),
            ) {
                target_row.copy_from_slice(source_row);
            }
        }
    });
    Some(CoarseTile {
        width,
        height,
        pixels,
        hash: coarse_hash(source, layer_index, layer, lod, cx, cy),
        has_content,
        complete,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adjustment::BasicAdjustment;
    use crate::blend::BlendMode;
    use crate::frame::TileData;
    use crate::frame::tests::TestFrame;
    use crate::frame::{LayerTransform, Viewport};

    fn layer(width: u32, height: u32) -> LayerDesc {
        LayerDesc {
            uid: 1,
            width,
            height,
            opacity: 255,
            blend: BlendMode::Normal,
            adjustment: BasicAdjustment::NONE,
            transform: LayerTransform::IDENTITY,
            visible: true,
            mask: None,
            clipping_mask: false,
        }
    }

    fn frame(width: u32, height: u32) -> TestFrame {
        let mut frame = TestFrame::new(Viewport {
            texture_width: 32,
            texture_height: 32,
            document_width: width,
            document_height: height,
            page_x: 0.0,
            page_y: 0.0,
            page_width: 32.0,
            page_height: 32.0,
        });
        frame.push(
            layer(width, height),
            width.div_ceil(256),
            height.div_ceil(256),
        );
        frame
    }

    #[test]
    fn lod_zero_is_the_tile_itself() {
        let frame = frame(300, 260);
        let tile = assemble(&frame, 0, &frame.layer(0), 0, 1, 1, None).expect("tile");
        assert_eq!((tile.width, tile.height), (44, 4));
        assert!(tile.has_content);
        assert_eq!(tile.hash, coarse_hash(&frame, 0, &frame.layer(0), 0, 1, 1));
    }

    #[test]
    fn lod_one_gathers_four_tiles_into_one_slice() {
        let frame = frame(2048, 2048);
        let layer = frame.layer(0);
        let tile = assemble(&frame, 0, &layer, 1, 0, 0, None).expect("tile");
        assert_eq!((tile.width, tile.height), (256, 256));
        // The top-left pixel is the top-left sub-tile's LOD 1 mip pixel.
        let sub = frame.tile(0, 1, 0, 0).expect("sub-tile mip").pixels[..4].to_vec();
        assert_eq!(&tile.pixels[..4], &sub[..]);
        // The furthest coarse tile is the last full slice.
        let furthest = 3;
        let tile = assemble(&frame, 0, &layer, 1, furthest, 0, None).expect("tile");
        assert_eq!(tile.width, 256);
    }

    /// A source that can name its blocks but refuses to produce mip pixels.
    struct HashOnlySource {
        tile_calls: std::cell::Cell<usize>,
    }

    impl FrameSource for HashOnlySource {
        fn layer_count(&self) -> usize {
            1
        }

        fn layer(&self, _index: usize) -> LayerDesc {
            layer(2048, 2048)
        }

        fn tile(&self, _layer: usize, _lod: u32, _tx: u32, _ty: u32) -> Option<TileData<'_>> {
            self.tile_calls.set(self.tile_calls.get() + 1);
            panic!("coarse_hash must not read mip pixels");
        }

        fn tile_block_id(&self, _layer: usize, tx: u32, ty: u32) -> Option<u64> {
            Some((u64::from(tx) << 32) | u64::from(ty) | 1)
        }
    }

    #[test]
    fn coarse_hash_reads_block_ids_without_mip_pixels() {
        let source = HashOnlySource {
            tile_calls: std::cell::Cell::new(0),
        };
        let desc = layer(2048, 2048);
        let hash = coarse_hash(&source, 0, &desc, 2, 0, 0);
        assert_eq!(source.tile_calls.get(), 0, "no tile() call at a coarse LOD");
        assert_ne!(hash, FNV_OFFSET);
    }

    #[test]
    fn a_changed_block_changes_the_hash() {
        let mut frame = frame(300, 260);
        let before = coarse_hash(&frame, 0, &frame.layer(0), 0, 0, 0);
        frame.layers[0].tiles[0].as_mut().expect("tile").block_id += 1;
        let after = coarse_hash(&frame, 0, &frame.layer(0), 0, 0, 0);
        assert_ne!(before, after);
    }

    #[test]
    fn coarse_block_lookup_reports_content_without_pixels() {
        let source = frame(300, 260);
        assert!(coarse_has_blocks(&source, 0, &source.layer(0), 0, 0, 0));
        let mut blank = frame(300, 260);
        blank.layers[0].tiles.fill(None);
        assert!(!coarse_has_blocks(&blank, 0, &blank.layer(0), 0, 0, 0));
    }

    #[test]
    fn blank_source_tiles_leave_no_content() {
        let mut frame = frame(300, 260);
        frame.layers[0].tiles.fill(None);
        let tile = assemble(&frame, 0, &frame.layer(0), 0, 0, 0, None).expect("tile");
        assert!(!tile.has_content);
        assert!(tile.pixels.iter().all(|byte| *byte == 0));
    }

    #[test]
    fn an_expired_deadline_defers_between_sub_tiles_and_a_full_gather_resumes() {
        use std::time::{Duration, Instant};

        let frame = frame(2048, 2048);
        let layer = frame.layer(0);
        let expired = Instant::now().checked_sub(Duration::from_millis(1));
        let partial = assemble(&frame, 0, &layer, 1, 0, 0, expired).expect("tile");
        assert!(!partial.complete, "the deadline stops the gather");
        assert!(
            partial.pixels.iter().all(|byte| *byte == 0),
            "an expired deadline copies nothing"
        );
        let full = assemble(&frame, 0, &layer, 1, 0, 0, None).expect("tile");
        assert!(full.complete);
        assert!(full.has_content);
    }
}
