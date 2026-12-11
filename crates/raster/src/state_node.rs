//! Persistent pixel ownership: immutable `StateNode`s over packed tile-major
//! `Arc<[u8]>` buffers, honoring invariants I1 through I9.

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Weak};

// Test-only independent reference copy, used only by the `cfg(test)` helpers.
#[cfg(test)]
use crate::reference::{PackedView, PixelReader, assert_byte_eq};

/// Canonical tile edge in pixels. Tile-grid sites in this package, in core and
/// in the app repeat this value, so a change must update them all.
pub const TILE: u32 = 256;

pub type StateNodeId = u64;

/// Live-object counter for leak tests. Tile buffers are tracked by `Arc`
/// refcounts instead, because one packed buffer is shared by many `TileRef`s.
pub(crate) static LIVE_STATE_NODES: AtomicUsize = AtomicUsize::new(0);

/// Layer dims + version/epoch stamp.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StateMeta {
    pub width: u32,
    pub height: u32,
    /// bumped on each COW.
    pub version: u64,
    pub epoch: u64,
}

impl StateMeta {
    pub fn new(width: u32, height: u32, version: u64, epoch: u64) -> Self {
        StateMeta {
            width,
            height,
            version,
            epoch,
        }
    }
}

/// An immutable tile: a subarray of the shared packed buffer, or a fresh
/// `Arc<[u8]>` for one COW-edited tile.
#[derive(Debug)]
pub struct TileRef {
    pub grid_x: u32,
    pub grid_y: u32,
    /// clipped (right/partial) width.
    pub w: u32,
    /// clipped (bottom/partial) height.
    pub h: u32,
    /// Byte offset of this tile within `block` (0 for a fresh COW tile).
    pub offset: usize,
    /// THE tile byte buffer (Arc, not StateNodeId). Shared by untouched tiles.
    pub block: Arc<[u8]>,
}

impl TileRef {
    /// Build a tile ref that is a SUBARRAY of the shared packed buffer.
    pub fn subarray(
        grid_x: u32,
        grid_y: u32,
        w: u32,
        h: u32,
        offset: usize,
        block: Arc<[u8]>,
    ) -> Self {
        let len = (w * h * 4) as usize;
        assert!(offset + len <= block.len(), "subarray over-read");
        TileRef {
            grid_x,
            grid_y,
            w,
            h,
            offset,
            block,
        }
    }

    /// Build a COW tile that owns a fresh block; `bytes` is copied exactly once.
    pub fn owning(grid_x: u32, grid_y: u32, w: u32, h: u32, bytes: &[u8]) -> Self {
        assert_eq!((w * h * 4) as usize, bytes.len(), "owning tile byte len");
        TileRef {
            grid_x,
            grid_y,
            w,
            h,
            offset: 0,
            block: bytes.into(),
        }
    }

    /// Zero-allocation borrow of this tile's clipped bytes.
    pub fn bytes(&self) -> &[u8] {
        let len = (self.w * self.h * 4) as usize;
        &self.block[self.offset..self.offset + len]
    }

    /// Injective `(data_ptr, offset)` identity for the touch-set map: distinct
    /// tiles never collide, and an untouched tile keeps its key across COW.
    pub fn identity_key(&self) -> (usize, usize) {
        (self.block.as_ref().as_ptr() as usize, self.offset)
    }

    fn clone_for_ret(&self) -> TileRef {
        TileRef {
            grid_x: self.grid_x,
            grid_y: self.grid_y,
            w: self.w,
            h: self.h,
            offset: self.offset,
            block: self.block.clone(),
        }
    }
}

/// Immutable state descriptor: the tiles' `Arc<[u8]>` buffers, never pixels
/// owned directly. Immutable after publication.
#[derive(Debug)]
pub struct StateNode {
    pub id: StateNodeId,
    /// tile-major order (CANONICAL PACK ORDER: tx outer, ty inner).
    pub tiles: Vec<TileRef>,
    pub meta: StateMeta,
}
impl StateNode {
    pub fn new(id: StateNodeId, tiles: Vec<TileRef>, meta: StateMeta) -> Self {
        LIVE_STATE_NODES.fetch_add(1, Ordering::SeqCst);
        StateNode { id, tiles, meta }
    }

    /// Materialize as row-major RGBA for restores across a bitmap size change,
    /// where tile patches are meaningless. Other paths keep per-tile deltas.
    pub fn to_row_major(&self) -> Vec<u8> {
        let width = self.meta.width as usize;
        let height = self.meta.height as usize;
        let mut out = vec![0u8; width * height * 4];
        for tile in &self.tiles {
            let origin_x = tile.grid_x as usize * TILE as usize;
            let origin_y = tile.grid_y as usize * TILE as usize;
            let tile_w = tile.w as usize;
            let tile_h = tile.h as usize;
            let bytes = tile.bytes();
            for row in 0..tile_h {
                let src = row * tile_w * 4;
                let dst = ((origin_y + row) * width + origin_x) * 4;
                out[dst..dst + tile_w * 4].copy_from_slice(&bytes[src..src + tile_w * 4]);
            }
        }
        out
    }
}

impl Drop for StateNode {
    fn drop(&mut self) {
        LIVE_STATE_NODES.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Weak index of live states. History, the layer base and the current state
/// own the strong `Arc`s, so eviction and layer drop reclaim states (I6, I7).
pub struct Arena {
    map: HashMap<StateNodeId, Weak<StateNode>>,
    next_id: StateNodeId,
}

impl Arena {
    pub fn new() -> Self {
        Arena {
            map: HashMap::new(),
            next_id: 0,
        }
    }

    pub fn allocate_id(&mut self) -> StateNodeId {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    /// Publish a node; returns the strong Arc. Only the Weak is retained.
    pub fn insert(&mut self, node: StateNode) -> Arc<StateNode> {
        let arc = Arc::new(node);
        let id = arc.id;
        self.map.insert(id, Arc::downgrade(&arc));
        arc
    }
}

impl Default for Arena {
    fn default() -> Self {
        Arena::new()
    }
}

/// Byte-free seam over the current canonical `StateNode`; pixel bytes stay in
/// the shared `Arc<[u8]>` buffers.
pub struct LayerState {
    /// Scopes the state to one layer (I8). No reader yet; kept so two layers'
    /// states cannot be mixed without a visible identity.
    #[allow(dead_code)]
    layer_id: String,
    arena: Arena,
    current_id: StateNodeId,
    /// The layer's permanent anchor state (state[0]); always alive.
    base: Arc<StateNode>,
    /// Strong `Arc` of the live current state, kept in lockstep with
    /// `current_id`; the caller owns any cursor or history stream.
    current_arc: Arc<StateNode>,
}

/// Build a fully-populated StateNode from row-major bytes (edge tiles clipped).
pub fn tiled_state_node(
    id: StateNodeId,
    w: u32,
    h: u32,
    row_major: &[u8],
    epoch: u64,
) -> StateNode {
    assert_eq!((w * h * 4) as usize, row_major.len(), "row-major len");
    let tiles_w = w.div_ceil(TILE);
    let tiles_h = h.div_ceil(TILE);
    // ONE pre-sized packed buffer for the base layer, avoiding the
    // realloc-doubling ingest regression; clipped tiles concatenate to w*h*4.
    let tile_count = (tiles_w * tiles_h) as usize;
    let mut packed = Vec::with_capacity((w * h * 4) as usize);
    let mut offsets = Vec::with_capacity(tile_count);
    for tx in 0..tiles_w {
        for ty in 0..tiles_h {
            let x0 = tx * TILE;
            let y0 = ty * TILE;
            let tw = (w - x0).min(TILE);
            let th = (h - y0).min(TILE);
            offsets.push(packed.len());
            for r in 0..th {
                let src = ((y0 + r) * w + x0) as usize * 4;
                let len = (tw * 4) as usize;
                packed.extend_from_slice(&row_major[src..src + len]);
            }
        }
    }
    let packed: Arc<[u8]> = packed.into();
    let mut tiles = Vec::with_capacity(tile_count);
    let mut oi = 0usize;
    for tx in 0..tiles_w {
        for ty in 0..tiles_h {
            let x0 = tx * TILE;
            let y0 = ty * TILE;
            let tw = (w - x0).min(TILE);
            let th = (h - y0).min(TILE);
            tiles.push(TileRef::subarray(
                tx,
                ty,
                tw,
                th,
                offsets[oi],
                packed.clone(),
            ));
            oi += 1;
        }
    }
    StateNode::new(
        id,
        tiles,
        StateMeta {
            width: w,
            height: h,
            version: 0,
            epoch,
        },
    )
}

/// A change region in absolute layer pixels, `w*h*4` straight-alpha bytes:
/// a full clipped tile or a sub-tile dirty rect.
pub struct RegionChange {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
    pub data: Vec<u8>,
}

impl RegionChange {
    pub fn new(x: u32, y: u32, w: u32, h: u32, data: Vec<u8>) -> Self {
        RegionChange { x, y, w, h, data }
    }
}

#[cfg(test)]
mod bench;
mod cow;
#[cfg(test)]
mod tests;
