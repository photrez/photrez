use std::sync::atomic::{AtomicUsize, Ordering};

/// Canonical tile edge in pixels. Tile-grid sites in this package, in core and
/// in the app repeat this value, so a change must update them all.
pub const TILE: u32 = 256;

/// Live-object counter for leak tests.
pub(crate) static LIVE_STATE_NODES: AtomicUsize = AtomicUsize::new(0);

/// One immutable snapshot of a layer's sparse tile grid, shared by the live
/// layer and the history entries that reference it.
#[derive(Debug)]
pub struct StateNode {
    pub grid: TileGrid,
    pub epoch: u64,
}

impl StateNode {
    pub fn new(grid: TileGrid, epoch: u64) -> Self {
        LIVE_STATE_NODES.fetch_add(1, Ordering::SeqCst);
        StateNode { grid, epoch }
    }

    /// Materialize as row-major RGBA for cold I/O boundaries (save, export,
    /// print) and for restores across a bitmap size change.
    pub fn to_row_major(&self) -> Vec<u8> {
        self.grid.to_row_major()
    }
}

impl Drop for StateNode {
    fn drop(&mut self) {
        LIVE_STATE_NODES.fetch_sub(1, Ordering::SeqCst);
    }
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

pub use grid::TileGrid;
mod grid;

#[cfg(test)]
mod bench;
#[cfg(test)]
mod tests;
