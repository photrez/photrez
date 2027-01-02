// History-cursor methods of DocumentCore: the pixel step, the unified undo and
// redo entry points, and the StateNode delta helpers. The payload types live in
// `history/payload.rs`.

use super::DocumentCore;
use crate::raster::state_node::StateNode;
use crate::raster::tile::TilePatch;
#[cfg(test)]
use crate::wire::ProtocolError;
use std::collections::HashSet;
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

pub(crate) use payload::{EntryPayload, HistoryEntry, MaskDelta, PixelDelta};

pub(crate) fn mask_state_delta_memory_cost(
    before: Option<&Arc<crate::raster::mask::MaskStateNode>>,
    after: Option<&Arc<crate::raster::mask::MaskStateNode>>,
) -> u64 {
    match (before, after) {
        (Some(before), Some(after)) => {
            before.grid.delta_bytes(&after.grid) + after.grid.delta_bytes(&before.grid)
        }
        (Some(node), None) | (None, Some(node)) => node.grid.byte_size(),
        (None, None) => 0,
    }
}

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

    /// The before/after state pairs one entry retains for its pixel half.
    fn entry_pixel_pairs(entry: &HistoryEntry) -> Vec<(&Arc<StateNode>, &Arc<StateNode>)> {
        match &entry.payload {
            EntryPayload::Pixel { before, after, .. } => vec![(before, after)],
            EntryPayload::MultiPixel { deltas } => deltas
                .iter()
                .map(|delta| (&delta.before, &delta.after))
                .collect(),
            EntryPayload::Native { pixel_deltas, .. } => pixel_deltas
                .iter()
                .map(|delta| (&delta.before, &delta.after))
                .collect(),
            EntryPayload::Mask { .. } => Vec::new(),
        }
    }

    /// Unique tile bytes of every history suffix: `suffix[i]` is the
    /// de-duplicated byte total of `entries[i..]`. One pass from the newest
    /// entry backward, counting only the blocks that differ between an
    /// entry's before and after at each tile position: an untouched tile is
    /// still owned by the live layer and costs the history nothing.
    fn entry_unique_bytes(
        entry: &HistoryEntry,
        seen: &mut HashSet<u64>,
        seen_masks: &mut HashSet<u64>,
    ) -> u64 {
        let mut bytes = 0u64;
        for (before, after) in Self::entry_pixel_pairs(entry) {
            let tiles_w = before.grid.tiles_w().max(after.grid.tiles_w());
            let tiles_h = before.grid.tiles_h().max(after.grid.tiles_h());
            for ty in 0..tiles_h {
                for tx in 0..tiles_w {
                    let old = before.grid.tile_block(tx, ty);
                    let new = after.grid.tile_block(tx, ty);
                    if old.map(|block| block.id()) == new.map(|block| block.id()) {
                        continue;
                    }
                    for block in [old, new].into_iter().flatten() {
                        if seen.insert(block.id()) {
                            bytes += block.lod0().len() as u64;
                        }
                    }
                }
            }
        }
        type MaskPair<'a> = (
            Option<&'a Arc<crate::raster::mask::MaskStateNode>>,
            Option<&'a Arc<crate::raster::mask::MaskStateNode>>,
        );
        let mask_pairs: Vec<MaskPair<'_>> = match &entry.payload {
            EntryPayload::Mask { before, after, .. } => vec![(Some(before), Some(after))],
            EntryPayload::Native { mask_deltas, .. } => mask_deltas
                .iter()
                .map(|delta| (delta.before.as_ref(), delta.after.as_ref()))
                .collect(),
            EntryPayload::Pixel { .. } | EntryPayload::MultiPixel { .. } => Vec::new(),
        };
        for (before, after) in mask_pairs {
            let tiles_w = before
                .map_or(0, |n| n.grid.tiles_w())
                .max(after.map_or(0, |n| n.grid.tiles_w()));
            let tiles_h = before
                .map_or(0, |n| n.grid.tiles_h())
                .max(after.map_or(0, |n| n.grid.tiles_h()));
            for ty in 0..tiles_h {
                for tx in 0..tiles_w {
                    let old = before.and_then(|n| n.grid.tile_block(tx, ty));
                    let new = after.and_then(|n| n.grid.tile_block(tx, ty));
                    if old.map(|block| block.id()) == new.map(|block| block.id()) {
                        continue;
                    }
                    for block in [old, new].into_iter().flatten() {
                        if seen_masks.insert(block.id()) {
                            bytes += block.bytes().len() as u64;
                        }
                    }
                }
            }
        }
        bytes
    }

    fn prefix_pixel_bytes(&self) -> Vec<u64> {
        let mut seen: HashSet<u64> = HashSet::new();
        let mut seen_masks: HashSet<u64> = HashSet::new();
        let mut prefix = vec![0u64; self.entries.len() + 1];
        for (index, entry) in self.entries.iter().enumerate() {
            prefix[index + 1] =
                prefix[index] + Self::entry_unique_bytes(entry, &mut seen, &mut seen_masks);
        }
        prefix
    }

    fn suffix_pixel_bytes(&self) -> Vec<u64> {
        let mut seen: HashSet<u64> = HashSet::new();
        let mut seen_masks: HashSet<u64> = HashSet::new();
        let mut suffix = vec![0u64; self.entries.len() + 1];
        for index in (0..self.entries.len()).rev() {
            suffix[index] = suffix[index + 1]
                + Self::entry_unique_bytes(&self.entries[index], &mut seen, &mut seen_masks);
        }
        suffix
    }

    /// Retained pixel bytes of the history stream, de-duplicated by tile
    /// identity across every retained entry.
    pub fn history_bytes(&self) -> u64 {
        self.suffix_pixel_bytes().first().copied().unwrap_or(0)
    }

    /// Cheap upper-bound estimate from the per-entry costs already computed on
    /// commit; no tile walk. Used only to skip exact accounting under budget.
    pub fn approximate_history_bytes(&self) -> u64 {
        self.entries
            .iter()
            .map(|entry| entry.memory_cost_bytes)
            .sum()
    }

    /// Evict history until the retained pixel bytes fit `budget`. The redo
    /// tail is unapplied, so it goes before any entry below the cursor.
    pub fn trim_to_byte_budget(&mut self, budget: u64) {
        let prefix = self.prefix_pixel_bytes();
        if prefix[self.entries.len()] <= budget {
            return;
        }
        while self.entries.len() > self.cursor && prefix[self.entries.len()] > budget {
            self.entries.pop();
            self.history_pruned = true;
        }
        if self.entries.is_empty() || prefix[self.entries.len()] <= budget {
            return;
        }
        let suffix = self.suffix_pixel_bytes();
        let drop_count = suffix
            .iter()
            .position(|&bytes| bytes <= budget)
            .unwrap_or(self.entries.len());
        if drop_count > 0 {
            self.history_floor = Some(self.entries[drop_count - 1].seq);
            self.entries.drain(0..drop_count);
            self.cursor = self.cursor.saturating_sub(drop_count);
            self.history_pruned = true;
        }
    }
}
