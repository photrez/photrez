//! The canonical per-layer pixel owner: one sparse copy-on-write tile grid
//! plus the monotonic cache-validity epoch the host-side derived cache tracks.

use std::sync::Arc;

use crate::state_node::{RegionChange, StateNode, TileGrid};

/// Authoritative pixel owner for one layer. The current `StateNode` is shared
/// with the document's pixel history, so an undo is an `Arc` swap, not a byte
/// copy. `epoch` is bumped on every canonical mutation so the host's derived
/// cache can detect staleness.
pub struct PixelLayer {
    pub width: u32,
    pub height: u32,
    current: Arc<StateNode>,
    /// Monotonic cache-validity counter. 0 at creation; +1 per canonical mutation.
    epoch: u64,
}

impl PixelLayer {
    /// `pixels` must be exactly `width*height*4` RGBA bytes (the seeding source).
    /// All-zero tiles are dropped, so a blank layer holds no pixel bytes.
    pub fn new(width: u32, height: u32, pixels: Vec<u8>) -> Self {
        assert_eq!(
            pixels.len(),
            width as usize * height as usize * 4,
            "pixel buffer size mismatch"
        );
        let grid = TileGrid::from_row_major(width, height, &pixels);
        Self {
            width,
            height,
            current: Arc::new(StateNode::new(grid, 0)),
            epoch: 0,
        }
    }

    /// A blank layer: sparse metadata only, no tile bytes.
    pub fn new_sparse(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            current: Arc::new(StateNode::new(TileGrid::new(width, height), 0)),
            epoch: 0,
        }
    }

    /// A layer sharing an existing immutable state; the next edit COWs it.
    pub fn from_state(width: u32, height: u32, state: Arc<StateNode>) -> Self {
        Self {
            width,
            height,
            current: state,
            epoch: 0,
        }
    }

    pub fn grid(&self) -> &TileGrid {
        &self.current.grid
    }

    /// The live immutable state; history entries hold the same allocation.
    pub fn current_state(&self) -> Arc<StateNode> {
        Arc::clone(&self.current)
    }

    /// Re-anchor to a state owned by the history stream (undo/redo): O(1).
    pub fn set_current(&mut self, node: Arc<StateNode>) {
        self.width = node.grid.width();
        self.height = node.grid.height();
        self.current = node;
    }

    /// COW change regions into the current state and return the
    /// `(before, after)` pair for a history entry. Untouched tiles keep their
    /// `Arc` identity; only intersecting tiles are rebuilt.
    pub fn cow_batch(
        &mut self,
        changes: &[RegionChange],
        epoch: u64,
    ) -> (Arc<StateNode>, Arc<StateNode>) {
        let before = Arc::clone(&self.current);
        let after = Arc::new(StateNode::new(before.grid.cow_batch(changes), epoch));
        self.current = Arc::clone(&after);
        (before, after)
    }

    pub fn tile(&self, tx: u32, ty: u32) -> Option<&Arc<[u8]>> {
        self.current.grid.tile(tx, ty)
    }

    pub fn tile_dims(&self, tx: u32, ty: u32) -> (u32, u32) {
        self.current.grid.tile_dims(tx, ty)
    }

    pub fn pixel_at(&self, x: u32, y: u32) -> [u8; 4] {
        self.current.grid.pixel_at(x, y)
    }

    pub fn read_region(&self, x: u32, y: u32, w: u32, h: u32) -> Vec<u8> {
        self.current.grid.read_region(x, y, w, h)
    }

    pub fn read_row_into(&self, x: u32, y: u32, w: u32, out: &mut [u8]) {
        self.current.grid.read_row_into(x, y, w, out);
    }

    /// Read back a region for verification/transport (bounded by the caller).
    pub fn snapshot_region(&self, x: i64, y: i64, w: usize, h: usize) -> Vec<u8> {
        assert!(x >= 0 && y >= 0, "snapshot region must be non-negative");
        self.current
            .grid
            .read_region(x as u32, y as u32, w as u32, h as u32)
    }

    /// Cold materialization for save, export, print, and whole-layer reads.
    pub fn to_row_major(&self) -> Vec<u8> {
        self.current.grid.to_row_major()
    }

    /// Enumerate every tile of the layer (256-grid) as absolute TilePatches,
    /// blank tiles included as zero bytes.
    #[cfg(test)]
    pub fn all_tiles(&self) -> Vec<crate::tile::TilePatch> {
        use crate::state_node::TILE;
        use crate::tile::TilePatch;
        let mut out = Vec::new();
        let tiles_w = self.width.div_ceil(TILE);
        let tiles_h = self.height.div_ceil(TILE);
        for ty in 0..tiles_h {
            for tx in 0..tiles_w {
                let (w, h) = self.tile_dims(tx, ty);
                if w == 0 || h == 0 {
                    continue;
                }
                out.push(TilePatch {
                    x: (tx * TILE) as i64,
                    y: (ty * TILE) as i64,
                    w: w as usize,
                    h: h as usize,
                    data: self.read_region(tx * TILE, ty * TILE, w, h),
                });
            }
        }
        out
    }

    pub fn epoch(&self) -> u64 {
        self.epoch
    }

    /// Record one canonical mutation and return the new counter.
    pub fn bump_epoch(&mut self) -> u64 {
        self.epoch += 1;
        self.epoch
    }
}
