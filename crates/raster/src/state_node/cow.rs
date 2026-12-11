use super::*;

impl Arena {
    /// Re-index an already-existing `Arc` into the arena as a `Weak`, so a
    /// state returned by undo/redo stays reachable. Idempotent.
    pub fn insert_weak_for(&mut self, node: &Arc<StateNode>) {
        self.map.insert(node.id, Arc::downgrade(node));
    }
}

impl LayerState {
    pub fn new(layer_id: impl Into<String>, w: u32, h: u32, row_major: &[u8], epoch: u64) -> Self {
        assert!(w > 0 && h > 0, "layer dims must be > 0");
        let mut arena = Arena::new();
        let base_id = arena.allocate_id();
        let base = arena.insert(tiled_state_node(base_id, w, h, row_major, epoch));
        let current_id = base.id;
        let current_arc = base.clone();
        LayerState {
            layer_id: layer_id.into(),
            arena,
            current_id,
            base,
            current_arc,
        }
    }

    /// The live current state, kept in lockstep with `current_id`.
    fn current(&self) -> &Arc<StateNode> {
        &self.current_arc
    }

    pub fn current_state(&self) -> Arc<StateNode> {
        self.current().clone()
    }

    /// The permanent anchor state (`state[0]`). Always alive, so byte
    /// accounting must read it or it undercounts by a whole layer.
    pub fn base_state(&self) -> Arc<StateNode> {
        self.base.clone()
    }

    /// COW change regions into the current state and return the
    /// `(before, after)` pair for a history entry. The caller owns the cursor;
    /// only intersecting tiles are rebuilt (I3/I4/I9).
    pub fn cow_batch(
        &mut self,
        changes: &[RegionChange],
        epoch: u64,
    ) -> (Arc<StateNode>, Arc<StateNode>) {
        let before = self.current().clone();
        let w = before.meta.width;
        let h = before.meta.height;
        let mut tiles: Vec<TileRef> = before.tiles.iter().map(|t| t.clone_for_ret()).collect();
        for ch in changes {
            assert!(ch.w > 0 && ch.h > 0, "empty change region");
            assert_eq!(
                (ch.w * ch.h * 4) as usize,
                ch.data.len(),
                "RegionChange byte len"
            );
            assert!(
                ch.x + ch.w <= w && ch.y + ch.h <= h,
                "change region out of layer bounds"
            );
            for tile in &mut tiles {
                let tile_x = tile.grid_x * TILE;
                let tile_y = tile.grid_y * TILE;
                let tile_w = w.saturating_sub(tile_x).min(TILE);
                let tile_h = h.saturating_sub(tile_y).min(TILE);
                let rx0 = ch.x.max(tile_x);
                let ry0 = ch.y.max(tile_y);
                let rx1 = (ch.x + ch.w).min(tile_x + tile_w);
                let ry1 = (ch.y + ch.h).min(tile_y + tile_h);
                if rx0 >= rx1 || ry0 >= ry1 {
                    continue;
                }
                let mut new_bytes = tile.bytes().to_vec();
                for row in ry0..ry1 {
                    let t_row = (row - tile_y) as usize;
                    let r_row = (row - ch.y) as usize;
                    let d_off = t_row * tile_w as usize * 4 + ((rx0 - tile_x) as usize) * 4;
                    let s_off = r_row * ch.w as usize * 4 + ((rx0 - ch.x) as usize) * 4;
                    let len = ((rx1 - rx0) as usize) * 4;
                    new_bytes[d_off..d_off + len].copy_from_slice(&ch.data[s_off..s_off + len]);
                }
                *tile = TileRef::owning(tile.grid_x, tile.grid_y, tile_w, tile_h, &new_bytes);
            }
        }
        let id = self.arena.allocate_id();
        let after = self.arena.insert(StateNode::new(
            id,
            tiles,
            StateMeta::new(w, h, before.meta.version + 1, epoch),
        ));
        self.current_id = id;
        self.current_arc = after.clone();
        (before, after)
    }

    /// Re-anchor the current state to an externally-owned `Arc<StateNode>`
    /// after undo/redo, publishing it into the arena so `arena_has_current` holds.
    pub fn set_current(&mut self, node: Arc<StateNode>) {
        self.arena.insert_weak_for(&node);
        self.current_id = node.id;
        self.current_arc = node;
    }

    /// Transient tile-major view of the current state; never stored.
    #[cfg(test)]
    pub fn to_packed(&self) -> PackedView {
        let state = self.current();
        let cap: usize = state.tiles.iter().map(|t| (t.w * t.h * 4) as usize).sum();
        let mut out = Vec::with_capacity(cap);
        for t in &state.tiles {
            out.extend_from_slice(t.bytes());
        }
        PackedView {
            w: state.meta.width,
            h: state.meta.height,
            bytes: out,
        }
    }

    /// Reconstruct the current state as row-major (via tile-major round-trip).
    #[cfg(test)]
    pub fn to_row_major(&self) -> Vec<u8> {
        self.to_packed().to_row_major(TILE)
    }
}
