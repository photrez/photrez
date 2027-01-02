// The runtime document engine: the authoritative `DocumentCore` state and its
// history stream, the command families that change it, the structural-sharing
// layer set, and the duplicate-name planner. The layer model itself belongs to
// `photrez-document` and is re-exported from `document`.
//
// `DocumentCore` is the item the rest of the crate consumes; every submodule
// below stays private unless a sibling crate-private module needs it. The
// imports below are the shared surface the child modules pick up through
// `use super::*;`.

use crate::raster::state_node::StateNode;
use crate::raster::tile::TilePatch;
use crate::wire::ProtocolError;
use crate::wire::command::*;
use crate::wire::history::*;
use photrez_document::content::*;
use photrez_document::identity::*;
use std::collections::HashSet;
use std::sync::Arc;

use self::history::*;
use self::layer_set::*;

pub(crate) use canvas::crop_cos_sin;
pub(crate) use state::DocumentCore;

pub(crate) mod adjustment_bake;
mod apply;
mod canvas;
pub(crate) mod canvas_transform;
pub(crate) mod crop_bake;
pub(crate) mod duplicate_name;
pub(crate) mod history;
pub(crate) mod layer_set;
pub(crate) mod mask;
pub(crate) mod rasterize_bake;
mod state;
mod structural;

// DocumentCore behavior: forward/backward history helpers and the pixel-patch
// stream. The state fields + accessors live in `state.rs`.

impl DocumentCore {
    // Opens a forward native entry at the cursor. Truncates the forward
    // region (invariant: new command truncates redo). Returns the entry index.
    pub(crate) fn begin_forward(&mut self, label: &str) -> usize {
        if self.cursor < self.entries.len() {
            self.entries.truncate(self.cursor);
            self.history_pruned = true;
        }
        let seq = self.next_seq;
        self.next_seq += 1;
        let entry = HistoryEntry {
            seq,
            label: label.to_string(),
            memory_cost_bytes: 0,
            payload: EntryPayload::Native {
                // O(1): `LayerSet` is an `Arc`, so this shares the pre-change
                // set (with its per-layer Arc pointers) instead of cloning it.
                before: self.layers.clone(),
                after: LayerSet::empty(),
                // Document size as observed BEFORE the forward command mutates it.
                // Canvas arms set `self.doc_size` after this, so `doc_size_after`
                // is filled in by finish_forward.
                doc_size_before: self.doc_size,
                doc_size_after: None,
                pixel_deltas: Vec::new(),
                mask_deltas: Vec::new(),
            },
        };
        self.entries.push(entry);
        self.entries.len() - 1
    }

    pub(crate) fn finish_forward(&mut self, idx: usize) {
        if let Some(e) = self.entries.get_mut(idx)
            && let EntryPayload::Native {
                after,
                doc_size_after,
                ..
            } = &mut e.payload
        {
            // O(1): shares the post-change set (Arc bump), no layer clone.
            *after = self.layers.clone();
            // Document size as observed AFTER the forward command mutates it.
            *doc_size_after = self.doc_size;
        }
        self.cursor = self.entries.len();
        self.trim_history();
    }

    /// Merge the latest two adjacent native entries (no pixel deltas, same doc size) into one.
    pub(crate) fn coalesce_last_native_entry(&mut self) -> bool {
        if self.cursor < 2 || self.cursor != self.entries.len() {
            return false;
        }
        let can_merge = matches!(
            (&self.entries[self.cursor - 2].payload, &self.entries[self.cursor - 1].payload),
            (
                EntryPayload::Native {
                    pixel_deltas: prev_px,
                    mask_deltas: prev_masks,
                    doc_size_before: prev_before_size,
                    doc_size_after: prev_after_size,
                    ..
                },
                EntryPayload::Native {
                    pixel_deltas: last_px,
                    mask_deltas: last_masks,
                    doc_size_before: last_before_size,
                    doc_size_after: last_after_size,
                    ..
                }
            ) if prev_px.is_empty()
                && last_px.is_empty()
                && prev_masks.is_empty()
                && last_masks.is_empty()
                && prev_before_size == prev_after_size
                && last_before_size == last_after_size
        );
        if !can_merge {
            return false;
        }
        let Some(last) = self.entries.pop() else {
            return false;
        };
        let last_seq = last.seq;
        let EntryPayload::Native {
            after: last_after,
            doc_size_after: last_doc_size_after,
            ..
        } = last.payload
        else {
            return false;
        };
        if let Some(prev) = self.entries.last_mut()
            && let EntryPayload::Native {
                after,
                doc_size_after,
                ..
            } = &mut prev.payload
        {
            prev.seq = last_seq;
            *after = last_after;
            *doc_size_after = last_doc_size_after;
            self.cursor = self.entries.len();
            return true;
        }
        false
    }

    /// Evict the oldest entries once the total stream exceeds its cap. The
    /// cursor tracks the retained stream, so it moves down with each removal.
    pub(crate) fn trim_history(&mut self) {
        while self.entries.len() > self.max_entries {
            if self.entries.len() > self.cursor {
                // Unapplied redo entries are the newest history: drop them
                // before any entry below the cursor.
                self.entries.pop();
            } else {
                let oldest = self.entries.remove(0);
                self.history_floor = Some(oldest.seq);
                self.cursor = self.cursor.saturating_sub(1);
            }
            self.history_pruned = true;
        }
    }

    /// Whether an entry retains pixel data: a pixel step, or a metadata step
    /// with baked pixel deltas.
    fn entry_has_pixels(entry: &HistoryEntry) -> bool {
        match &entry.payload {
            EntryPayload::Pixel { .. } | EntryPayload::Mask { .. } => true,
            EntryPayload::MultiPixel { deltas } => !deltas.is_empty(),
            EntryPayload::Native {
                pixel_deltas,
                mask_deltas,
                ..
            } => !pixel_deltas.is_empty() || !mask_deltas.is_empty(),
        }
    }

    /// Causal FIFO: keep at most `max_depth` pixel-bearing entries by evicting
    /// strictly from the oldest end, so metadata and pixel undo order never
    /// drift apart.
    fn trim_pixel_history(&mut self) {
        let mut pixel_entries = self
            .entries
            .iter()
            .filter(|entry| Self::entry_has_pixels(entry))
            .count();
        while pixel_entries > self.max_depth {
            if self.entries.len() > self.cursor {
                // The redo tail is unapplied: drop it before removing a step
                // below the cursor, or redo could restore a superseded state.
                if self
                    .entries
                    .pop()
                    .is_some_and(|entry| Self::entry_has_pixels(&entry))
                {
                    pixel_entries -= 1;
                }
                self.history_pruned = true;
            } else if let Some(oldest) = self.entries.first() {
                if Self::entry_has_pixels(oldest) {
                    pixel_entries -= 1;
                }
                let oldest = self.entries.remove(0);
                self.history_floor = Some(oldest.seq);
                self.cursor = self.cursor.saturating_sub(1);
                self.history_pruned = true;
            } else {
                break;
            }
        }
    }

    /// Set the pixel-history depth and evict down to it immediately.
    pub fn set_max_depth(&mut self, depth: usize) {
        self.max_depth = depth;
        self.trim_pixel_history();
    }

    // ── Native pixel history (unified cursor) ──────────────────────
    // These reuse the SAME `entries`/`cursor`/`next_seq`/`version` as the
    // metadata path, so the `DocumentCore` is the single authoritative
    // history for a document. The change is stored as immutable
    // `Arc<StateNode>` (before/after) — NOT tile deltas — so undo/redo can
    // reconstruct the full state cheaply from the shared tile blocks. The
    // legacy per-layer `undo_stack`/`redo_stack` were removed; the
    // only pixel history is now this stream, bounded to `max_depth`.
    pub fn apply_pixel_patch(
        &mut self,
        layer_id: &str,
        before: Arc<StateNode>,
        after: Arc<StateNode>,
    ) -> u64 {
        if self.cursor < self.entries.len() {
            self.entries.truncate(self.cursor);
            self.history_pruned = true;
        }
        let seq = self.next_seq;
        self.next_seq += 1;
        let cost = state_node_delta_memory_cost(&before, &after);
        self.entries.push(HistoryEntry {
            seq,
            label: "pixel".to_string(),
            memory_cost_bytes: cost,
            payload: EntryPayload::Pixel {
                layer_id: layer_id.to_string(),
                before,
                after,
            },
        });
        self.cursor = self.entries.len();
        self.trim_pixel_history();
        self.trim_history();
        self.version += 1;
        self.version
    }

    pub(crate) fn apply_pixel_patches(&mut self, deltas: Vec<PixelDelta>) -> u64 {
        if self.cursor < self.entries.len() {
            self.entries.truncate(self.cursor);
            self.history_pruned = true;
        }
        let seq = self.next_seq;
        self.next_seq += 1;
        let cost: u64 = deltas
            .iter()
            .map(|delta| state_node_delta_memory_cost(&delta.before, &delta.after))
            .sum();
        self.entries.push(HistoryEntry {
            seq,
            label: "pixel".to_string(),
            memory_cost_bytes: cost,
            payload: EntryPayload::MultiPixel { deltas },
        });
        self.cursor = self.entries.len();
        self.trim_pixel_history();
        self.trim_history();
        self.version += 1;
        self.version
    }
    /// Fold a destructive step's pixel half into the metadata entry at `idx`.
    /// The engine owns no pixel buffer; `Document` computes the
    /// before/after nodes while it bakes and hands them back here, so one
    /// command undoes metadata AND pixels as a single history step.
    pub(crate) fn attach_pixel_deltas(&mut self, idx: usize, deltas: Vec<PixelDelta>) {
        let Some(entry) = self.entries.get_mut(idx) else {
            return;
        };
        let EntryPayload::Native { pixel_deltas, .. } = &mut entry.payload else {
            return;
        };
        let cost: u64 = deltas
            .iter()
            .map(|d| state_node_delta_memory_cost(&d.before, &d.after))
            .sum();
        *pixel_deltas = deltas;
        entry.memory_cost_bytes = entry.memory_cost_bytes.saturating_add(cost);
        self.trim_pixel_history();
    }

    pub(crate) fn attach_mask_deltas(&mut self, idx: usize, deltas: Vec<MaskDelta>) {
        let Some(entry) = self.entries.get_mut(idx) else {
            return;
        };
        let EntryPayload::Native { mask_deltas, .. } = &mut entry.payload else {
            return;
        };
        let cost: u64 = deltas
            .iter()
            .map(|d| mask_state_delta_memory_cost(d.before.as_ref(), d.after.as_ref()))
            .sum();
        mask_deltas.extend(deltas);
        entry.memory_cost_bytes = entry.memory_cost_bytes.saturating_add(cost);
        self.trim_pixel_history();
    }

    pub(crate) fn apply_mask_patch_entry(
        &mut self,
        layer_id: &str,
        before: Arc<crate::raster::mask::MaskStateNode>,
        after: Arc<crate::raster::mask::MaskStateNode>,
        label: &str,
    ) -> u64 {
        if self.cursor < self.entries.len() {
            self.entries.truncate(self.cursor);
            self.history_pruned = true;
        }
        let seq = self.next_seq;
        self.next_seq += 1;
        let cost = mask_state_delta_memory_cost(Some(&before), Some(&after));
        self.entries.push(HistoryEntry {
            seq,
            label: label.to_string(),
            memory_cost_bytes: cost,
            payload: EntryPayload::Mask {
                layer_id: layer_id.to_string(),
                before,
                after,
            },
        });
        self.cursor = self.entries.len();
        self.trim_pixel_history();
        self.trim_history();
        self.version += 1;
        self.version
    }

    pub fn invalidate_layer(&mut self, layer_id: &str) {
        // A layer resize/invalidate removes pixel entries from ANYWHERE
        // in the shared stream. `cursor` counts APPLIED entries
        // (`entries[0..cursor]`), so any removed entry whose original index was
        // BELOW the cursor was an applied entry and MUST decrement the cursor.
        // Clamping alone would leave a stale cursor pointing into the survivor
        // region, mis-marking a never-applied entry as applied and letting the
        // next undo/redo replay a state that was never committed.
        let old_cursor = self.cursor;
        let old = std::mem::take(&mut self.entries);
        let mut removed_below_cursor = 0usize;
        let mut kept = Vec::with_capacity(old.len());
        for (idx, mut entry) in old.into_iter().enumerate() {
            let mut drop_entry = matches!(
                &entry.payload,
                EntryPayload::Pixel { layer_id: l, .. } if l == layer_id
            );
            if !drop_entry {
                match &mut entry.payload {
                    EntryPayload::Native { pixel_deltas, .. } => {
                        let removed_cost: u64 = pixel_deltas
                            .iter()
                            .filter(|d| d.layer_id == layer_id)
                            .map(|d| state_node_delta_memory_cost(&d.before, &d.after))
                            .sum();
                        if removed_cost > 0 {
                            entry.memory_cost_bytes =
                                entry.memory_cost_bytes.saturating_sub(removed_cost);
                        }
                        pixel_deltas.retain(|d| d.layer_id != layer_id);
                    }
                    EntryPayload::MultiPixel { deltas } => {
                        let removed_cost: u64 = deltas
                            .iter()
                            .filter(|d| d.layer_id == layer_id)
                            .map(|d| state_node_delta_memory_cost(&d.before, &d.after))
                            .sum();
                        if removed_cost > 0 {
                            entry.memory_cost_bytes =
                                entry.memory_cost_bytes.saturating_sub(removed_cost);
                        }
                        deltas.retain(|d| d.layer_id != layer_id);
                        if deltas.is_empty() {
                            drop_entry = true;
                        }
                    }
                    EntryPayload::Pixel { .. } | EntryPayload::Mask { .. } => {}
                }
            }
            if drop_entry {
                if idx < old_cursor {
                    if kept.is_empty() {
                        // Only contiguous applied prefix removals move the floor.
                        self.history_floor = Some(entry.seq);
                    }
                    removed_below_cursor += 1;
                }
            } else {
                kept.push(entry);
            }
        }
        self.entries = kept;
        self.cursor = old_cursor
            .saturating_sub(removed_below_cursor)
            .min(self.entries.len());
    }
    pub fn cursor(&self) -> usize {
        self.cursor
    }

    #[cfg(test)]
    pub fn can_undo(&self) -> bool {
        self.cursor > 0
    }

    #[cfg(test)]
    pub fn can_redo(&self) -> bool {
        self.cursor < self.entries.len()
    }

    /// Rename the entry at the cursor tip. Labels are presentation metadata;
    /// callers use it after a pixel commit to record the tool that produced it.
    pub fn set_history_label(&mut self, label: &str) -> bool {
        if self.cursor == 0 {
            return false;
        }
        self.entries[self.cursor - 1].label = label.to_string();
        true
    }

    pub fn history_query(&self) -> HistoryQuery {
        let entries = self
            .entries
            .iter()
            .map(|e| HistoryEntryView {
                seq: e.seq,
                label: e.label.clone(),
                memory_cost_bytes: e.memory_cost_bytes,
            })
            .collect();
        HistoryQuery {
            cursor: self.cursor as u64,
            floor_seq: self.history_floor,
            entries,
        }
    }
}

#[cfg(test)]
mod tests;
