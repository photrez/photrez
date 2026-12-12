// History-cursor methods of DocumentCore: the pixel step and the unified undo
// and redo entry points. The payload types live in `history/payload.rs`.

use super::DocumentCore;
use crate::raster::state_node::StateNode;
use crate::raster::tile::TilePatch;
use crate::wire::projection::{ProtocolError, state_node_touched_patches};
use std::sync::Arc;

mod payload;

pub(crate) use payload::{EntryPayload, HistoryEntry, PixelDelta};

/// Pixel undo/redo transaction result: `(layer_id, delta TilePatches,
/// authoritative StateNode Arc)`. The delta is the dirty-region tile set, not the
/// full layer.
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
    /// tiles and do not move the cursor: a caller must route by
    /// `tip_payload_kind()` instead of consuming an atomic metadata step here.
    pub fn undo_pixel(&mut self) -> Result<PixelTxn, ProtocolError> {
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
    pub fn redo_pixel(&mut self) -> Result<PixelTxn, ProtocolError> {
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
