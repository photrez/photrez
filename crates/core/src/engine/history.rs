// History-cursor methods of DocumentCore: the pixel step, the unified undo and
// redo entry points, and the StateNode delta helpers. The payload types live in
// `history/payload.rs`.

use super::DocumentCore;
use crate::raster::state_node::StateNode;
use crate::raster::tile::TilePatch;
#[cfg(test)]
use crate::wire::ProtocolError;
use std::sync::Arc;

mod payload;

/// The delta tile set between two states: the tiles whose `Arc<[u8]>` identity
/// differs from the matching tile in `oth`. This is EXACTLY the set
/// `PixelLayer::cow_batch` re-tiled (untouched tiles share the same `Arc`), so
/// emitting only these reproduces the dirty-region delta geometry (clipped edge
/// tiles included), and a tile erased to blank emits a zero patch.
pub(crate) fn state_node_touched_patches(
    src: &Arc<StateNode>,
    oth: &Arc<StateNode>,
) -> Vec<TilePatch> {
    src.grid.delta_patches(&oth.grid)
}

/// Sum the byte cost of the delta tiles without materializing them: the cost
/// estimate has no per-tile buffer copy.
fn touched_delta_tiles_size(src: &Arc<StateNode>, oth: &Arc<StateNode>) -> u64 {
    src.grid.delta_bytes(&oth.grid)
}

/// Rough memory-cost estimate for a pixel history entry. Untouched tiles between
/// before/after are SHARED via `Arc`, so counting every tile in both states
/// overstates retention; count only the delta (touched) tiles of the transition.
pub(crate) fn state_node_delta_memory_cost(before: &Arc<StateNode>, after: &Arc<StateNode>) -> u64 {
    touched_delta_tiles_size(before, after) + touched_delta_tiles_size(after, before)
}

pub(crate) use payload::{EntryPayload, HistoryEntry, PixelDelta};

/// Pixel undo/redo transaction result: `(layer_id, delta TilePatches,
/// authoritative StateNode Arc)`. The delta is the dirty-region tile set, not the
/// full layer.
#[cfg(test)]
type PixelTxn = (
    Option<String>,
    Option<Vec<TilePatch>>,
    Option<Arc<StateNode>>,
);
impl DocumentCore {
    /// The pixel step for the `Pixel` entry at `idx`: undo replays `before`,
    /// redo replays `after`. Returns the affected layer, the dirty-region tiles
    /// to replay, and the canonical node to re-anchor.
    ///
    /// Pure: it does NOT move the cursor or bump the version, so every caller
    /// owns both. This is the single definition of "what a pixel step is" - the
    /// `Command::Undo`/`Command::Redo` walker and `undo_pixel`/`redo_pixel` must
    /// not each grow their own copy, or the two executors drift apart.
    pub(crate) fn pixel_step_at(
        &self,
        idx: usize,
        redo: bool,
    ) -> Option<(String, Vec<TilePatch>, Arc<StateNode>)> {
        let entry = self.entries.get(idx)?;
        match &entry.payload {
            EntryPayload::Pixel {
                layer_id,
                before,
                after,
            } => {
                let (node, other) = if redo {
                    (after, before)
                } else {
                    (before, after)
                };
                Some((
                    layer_id.clone(),
                    state_node_touched_patches(node, other),
                    node.clone(),
                ))
            }
            // Every other payload keeps the caller's existing behaviour.
            _ => None,
        }
    }
    /// Undo the entry just below the cursor. For `Pixel` entries returns the
    /// affected layer id, the materialized `before` tiles (to replay onto
    /// `PixelLayer.pixels`), and the `before` `Arc<StateNode>` (so the
    /// canonical layer state can be re-anchored). Non-pixel entries yield no
    /// tiles and do not move the cursor; the `Command::Undo` walker handles a
    /// metadata step instead.
    #[cfg(test)]
    pub(crate) fn undo_pixel(&mut self) -> Result<PixelTxn, ProtocolError> {
        if self.cursor == 0 {
            return Ok((None, None, None));
        }
        let idx = self.cursor - 1;
        if let Some(txn) = self.pixel_step_at(idx, false) {
            self.cursor -= 1;
            self.version += 1;
            let (layer_id, tiles, node) = txn;
            return Ok((Some(layer_id), Some(tiles), Some(node)));
        }
        Ok((None, None, None))
    }

    /// Redo the entry at the cursor. Symmetric to `undo_pixel` (returns `after`).
    #[cfg(test)]
    pub(crate) fn redo_pixel(&mut self) -> Result<PixelTxn, ProtocolError> {
        if self.cursor >= self.entries.len() {
            return Ok((None, None, None));
        }
        let idx = self.cursor;
        if let Some(txn) = self.pixel_step_at(idx, true) {
            self.cursor += 1;
            self.version += 1;
            let (layer_id, tiles, node) = txn;
            return Ok((Some(layer_id), Some(tiles), Some(node)));
        }
        Ok((None, None, None))
    }
}
