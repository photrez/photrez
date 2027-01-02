//! Byte accounting for the canonical pixel store: how many pixel bytes it
//! actually holds, and how many of them are retained once and referenced by more
//! than one committed state.
//!
//! The store has ONE byte population: the sparse tile graph. A layer's live
//! `StateNode` and every `Pixel` history entry's before/after `Arc<StateNode>`
//! reach `Arc<[u8]>` tile buffers. A TILE counts ONCE however many states
//! reference it; that de-duplication is the structural sharing a memory budget
//! has to be measured against. Blank tiles hold no bytes at all, so a blank
//! 8192x8192 layer contributes zero.
//!
//! What is deliberately NOT counted, because the store does not track it:
//! - the `StateNode` / `Arc` headers and the `Vec`s holding them;
//! - `Vec` over-allocation;
//! - the host's own raster generations and the host-side undo bookkeeping, which
//!   belong to another owner entirely.
//!
//! Cost. `history_tile_bytes` visits every committed state - one per layer plus
//! two per retained history entry, the stream being capped at its `max_depth` -
//! so it is O(states x stored tiles per state). It is a diagnostic probe; no
//! shipping path reads it.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use crate::engine::history::EntryPayload;

use super::Document;
use crate::raster::state_node::StateNode;

/// Pixel bytes retained by the tile graph, split by how many committed states
/// reference each TILE. Every field counts tiles the store actually holds; none
/// is re-derived from the layer dimensions.
///
/// The unit is the stored tile, identified by its `Arc<[u8]>` allocation
/// address. A tile is one allocation, so the key is exact: two states that share
/// a tile report the same address, and an edited tile is a fresh allocation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TileByteReport {
    /// Sum of the stored tile lengths over the DISTINCT tiles reachable from the
    /// per-layer current state and every retained history entry.
    pub total_bytes: u64,
    /// Of `total_bytes`, the bytes of tiles two or more committed states
    /// reference. An untouched tile keeps its identity across states, so it
    /// counts once here however many states reach it.
    pub shared_bytes: u64,
    /// `total_bytes - shared_bytes`: tiles only one state references.
    pub private_bytes: u64,
    /// Distinct tiles counted.
    pub tile_count: u64,
    /// Distinct committed states visited (per-layer current, plus each retained
    /// history entry's before/after).
    pub state_count: u64,
    /// Tile references visited across those states, BEFORE de-duplication. The
    /// gap against `tile_count` is how much sharing is in effect.
    pub tile_reference_count: u64,
}

/// One document's byte footprint, as read by the read-only
/// `Document::get_store_bytes` diagnostic probe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PixelStoreBytes {
    /// Layers holding a pixel grid in this document.
    pub layer_count: u64,
    /// Tile-graph bytes, counted once per distinct tile.
    pub tile_graph: TileByteReport,
    /// The store's whole pixel footprint (`tile_graph.total_bytes`).
    pub total_bytes: u64,
}

/// Per-tile tally while walking. `owners` is a set rather than a counter so that
/// the same state reached twice does not inflate the sharing term.
struct TileTally {
    bytes: u64,
    owners: HashSet<usize>,
}

impl Document {
    /// Tile-graph bytes, de-duplicated by tile identity.
    ///
    /// States walked: each layer's current `Arc<StateNode>`, then each `Pixel`
    /// entry's before/after pair. `pending_pixel` is drained by `take()` inside
    /// the command that fills it (`Document::apply_command`), so it is `None`
    /// whenever this walk can run.
    pub fn history_tile_bytes(&self) -> TileByteReport {
        let mut tiles: HashMap<usize, TileTally> = HashMap::new();
        let mut states: HashSet<usize> = HashSet::new();
        let mut tile_reference_count: u64 = 0;

        let visit = |tiles: &mut HashMap<usize, TileTally>,
                     states: &mut HashSet<usize>,
                     refs: &mut u64,
                     node: &Arc<StateNode>| {
            // The current state is ALSO an entry's `after` (its `before` after
            // an undo), so the same state arrives more than once. Visiting it
            // once keeps `tile_reference_count` the number of references that
            // EXIST rather than the number of times the walk passed over them.
            let state = Arc::as_ptr(node) as usize;
            if !states.insert(state) {
                return;
            }
            for (identity, bytes) in node.grid.allocations() {
                *refs += 1;
                tiles
                    .entry(identity)
                    .or_insert_with(|| TileTally {
                        bytes,
                        owners: HashSet::new(),
                    })
                    .owners
                    .insert(state);
            }
        };

        let visit_mask = |tiles: &mut HashMap<usize, TileTally>,
                          states: &mut HashSet<usize>,
                          refs: &mut u64,
                          node: &Arc<crate::raster::mask::MaskStateNode>| {
            let state = Arc::as_ptr(node) as usize;
            if !states.insert(state) {
                return;
            }
            for (identity, bytes) in node.grid.allocations() {
                *refs += 1;
                tiles
                    .entry(identity)
                    .or_insert_with(|| TileTally {
                        bytes,
                        owners: HashSet::new(),
                    })
                    .owners
                    .insert(state);
            }
        };

        for layer in self.layers.values() {
            visit(
                &mut tiles,
                &mut states,
                &mut tile_reference_count,
                &layer.current_state(),
            );
        }

        for mask in self.masks.values() {
            visit_mask(
                &mut tiles,
                &mut states,
                &mut tile_reference_count,
                &mask.current_state(),
            );
        }

        for entry in &self.history.entries {
            match &entry.payload {
                EntryPayload::Pixel { before, after, .. } => {
                    for node in [before, after] {
                        visit(&mut tiles, &mut states, &mut tile_reference_count, node);
                    }
                }
                EntryPayload::MultiPixel { deltas } => {
                    for delta in deltas {
                        for node in [&delta.before, &delta.after] {
                            visit(&mut tiles, &mut states, &mut tile_reference_count, node);
                        }
                    }
                }
                EntryPayload::Mask { before, after, .. } => {
                    for node in [before, after] {
                        visit_mask(&mut tiles, &mut states, &mut tile_reference_count, node);
                    }
                }
                EntryPayload::Native {
                    pixel_deltas,
                    mask_deltas,
                    ..
                } => {
                    for delta in pixel_deltas {
                        for node in [&delta.before, &delta.after] {
                            visit(&mut tiles, &mut states, &mut tile_reference_count, node);
                        }
                    }
                    for delta in mask_deltas {
                        for node in [&delta.before, &delta.after].into_iter().flatten() {
                            visit_mask(&mut tiles, &mut states, &mut tile_reference_count, node);
                        }
                    }
                }
            }
        }

        let total_bytes = tiles.values().map(|t| t.bytes).sum();
        let shared_bytes = tiles
            .values()
            .filter(|t| t.owners.len() > 1)
            .map(|t| t.bytes)
            .sum();
        TileByteReport {
            total_bytes,
            shared_bytes,
            private_bytes: total_bytes - shared_bytes,
            tile_count: tiles.len() as u64,
            state_count: states.len() as u64,
            tile_reference_count,
        }
    }

    /// Read-only byte footprint for one document: the sparse tile graph counted
    /// once per distinct tile.
    ///
    /// `&self` only - no buffer write, epoch bump, cursor move, `version()` bump
    /// or `Arc<StateNode>` mutation - and no pixel bytes are returned, so two
    /// calls on an unchanged document are byte-identical.
    ///
    /// Consumers: only this crate's byte-accounting tests, which drive
    /// `get_store_bytes` directly. Nothing in the shipping UI, and no production
    /// command, reads this - the probe is a diagnostic, so its cost never lands on
    /// a paint or undo path.
    pub fn get_store_bytes(&self) -> PixelStoreBytes {
        let tile_graph = self.history_tile_bytes();
        PixelStoreBytes {
            layer_count: self.layers.len() as u64,
            total_bytes: tile_graph.total_bytes,
            tile_graph,
        }
    }
}

#[cfg(test)]
mod tests;
