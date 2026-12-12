// The pixel-history delta helpers that translate Arc<StateNode> states to the
// host-facing TilePatch form, and the error DTO. The history view DTOs live in
// `wire::history`.

use crate::raster::state_node::{StateNode, TILE};
use crate::raster::tile::TilePatch;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Arc;

/// The delta tile set between two states: the tiles in `src` whose `TileRef`
/// `Arc<[u8]>` (shared packed subarray) identity differs from the matching tile
/// in `oth`. This is EXACTLY the set `LayerState::cow_batch` re-tiled (untouched
/// tiles share the packed `Arc` identity, per I3/I4/I9), so emitting only these
/// reproduces the dirty-region delta geometry (clipped edge tiles
/// included) WITHOUT shipping the whole layer over IPC on every undo/redo.
pub(crate) fn state_node_touched_patches(
    src: &Arc<StateNode>,
    oth: &Arc<StateNode>,
) -> Vec<TilePatch> {
    let oth_ids: HashMap<(u32, u32), (usize, usize)> = oth
        .tiles
        .iter()
        .map(|t| ((t.grid_x, t.grid_y), t.identity_key()))
        .collect();
    src.tiles
        .iter()
        .filter(|t| {
            oth_ids
                .get(&(t.grid_x, t.grid_y))
                .map(|key| *key != t.identity_key())
                .unwrap_or(true)
        })
        .map(|t| TilePatch {
            x: (t.grid_x as i64) * (TILE as i64),
            y: (t.grid_y as i64) * (TILE as i64),
            w: t.w as usize,
            h: t.h as usize,
            data: t.bytes().to_vec(),
        })
        .collect()
}
/// Sum the byte cost of the delta tiles WITHOUT materializing the per-tile
/// `Vec<u8>` (`data: t.bytes().to_vec()`) that `state_node_touched_patches`
/// would copy just to sum `w*h*4`. Iterates the touched tiles' dims directly
/// (zero buffer copy), so the commit-path memory-cost estimate has no full-tile
/// memcpy overhead.
fn touched_delta_tiles_size(src: &Arc<StateNode>, oth: &Arc<StateNode>) -> u64 {
    let oth_ids: HashMap<(u32, u32), (usize, usize)> = oth
        .tiles
        .iter()
        .map(|t| ((t.grid_x, t.grid_y), t.identity_key()))
        .collect();
    src.tiles
        .iter()
        .filter(|t| {
            oth_ids
                .get(&(t.grid_x, t.grid_y))
                .map(|key| *key != t.identity_key())
                .unwrap_or(true)
        })
        .map(|t| (t.w * t.h * 4) as u64)
        .sum()
}
/// Rough memory-cost estimate for a pixel history entry. Untouched tiles between
/// before/after are SHARED via `Arc`, so counting every tile in both states
/// overstates retention; count only the delta (touched) tiles of the transition.
pub(crate) fn state_node_delta_memory_cost(before: &Arc<StateNode>, after: &Arc<StateNode>) -> u64 {
    touched_delta_tiles_size(before, after) + touched_delta_tiles_size(after, before)
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ProtocolError {
    pub code: String,
    pub message: String,
}
