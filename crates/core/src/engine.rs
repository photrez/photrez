// The runtime document engine: the authoritative `DocumentCore` state and its
// history stream, the command families that change it, the structural-sharing layer
// set, the duplicate-name planner, and the projection and replica that bind
// `.ptz` file bytes to live state. The layer model itself belongs to
// `photrez-document` and is re-exported from `document`.
//
// `DocumentCore` is the item the rest of the crate consumes; every submodule
// below stays private unless a sibling crate-private module needs it. The
// imports below are the shared surface the child modules pick up through
// `use super::*;`.

use self::projection::{project_known_layer, project_new_layer};
use self::replica::PtzReplica;
use crate::raster::state_node::StateNode;
use crate::raster::tile::TilePatch;
use crate::wire::command::*;
use crate::wire::history::*;
use crate::wire::projection::*;
use photrez_document::content::*;
use photrez_document::identity::*;
use photrez_document::layer::*;
use std::collections::HashSet;
use std::sync::Arc;

use self::history::*;
use self::layer_set::*;

pub use canvas::crop_cos_sin;
pub use state::DocumentCore;

pub(crate) mod adjustment_bake;
mod apply;
mod canvas;
pub(crate) mod crop_bake;
pub(crate) mod duplicate_name;
pub(crate) mod history;
pub(crate) mod layer_set;
pub(crate) mod projection;
pub(crate) mod rasterize_bake;
pub(crate) mod replica;
mod state;
mod structural;

// DocumentCore behavior: forward/backward history helpers and the pixel-patch
// stream. The state fields + accessors live in `state.rs`.

impl DocumentCore {
    // Opens a forward native entry at the cursor. Truncates the forward
    // region (invariant: new command truncates redo). Returns the entry index.
    pub(crate) fn begin_forward(&mut self, label: &str, affected: &[String]) -> usize {
        self.entries.truncate(self.cursor);
        let seq = self.next_seq;
        self.next_seq += 1;
        let entry = HistoryEntry {
            seq,
            group_id: seq, // History stream: singleton groups only
            label: label.to_string(),
            affected_layer_ids: affected.to_vec(),
            version_before: self.version,
            version_after: self.version + 1,
            memory_cost_bytes: 0, // filled by finish_forward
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
            },
        };
        self.entries.push(entry);
        self.entries.len() - 1
    }

    pub(crate) fn finish_forward(&mut self, idx: usize) {
        // Unique-allocation cost, NOT `before + after` (which double-counts the
        // shared/unchanged layer Arc pointers across the two LayerSets).
        let cost = match self.entries.get(idx) {
            Some(e) => match &e.payload {
                EntryPayload::Native { before, .. } => {
                    Self::estimate_native_entry_cost(before, &self.layers)
                }
                _ => 0,
            },
            None => 0,
        };
        if let Some(e) = self.entries.get_mut(idx) {
            e.memory_cost_bytes = cost;
            if let EntryPayload::Native {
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
        }
        self.cursor = self.entries.len();
        self.trim_history();
    }

    /// Evict the oldest entries once the total stream exceeds its cap. The
    /// cursor tracks the retained stream, so it moves down with each removal.
    pub(crate) fn trim_history(&mut self) {
        while self.entries.len() > self.max_entries {
            self.entries.remove(0);
            self.cursor = self.cursor.saturating_sub(1);
        }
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
        self.entries.truncate(self.cursor);
        let seq = self.next_seq;
        self.next_seq += 1;
        let cost = state_node_delta_memory_cost(&before, &after);
        self.entries.push(HistoryEntry {
            seq,
            group_id: seq,
            label: "pixel".to_string(),
            affected_layer_ids: vec![layer_id.to_string()],
            version_before: self.version,
            version_after: self.version + 1,
            memory_cost_bytes: cost,
            payload: EntryPayload::Pixel {
                layer_id: layer_id.to_string(),
                before,
                after,
            },
        });
        self.cursor = self.entries.len();
        // Eviction: bound the pixel-only stream to `max_depth` entries.
        // FIFO remove of the oldest entry; at the tip, cursor tracks `entries.len()`.
        if self.entries.len() > self.max_depth {
            self.entries.remove(0);
            self.cursor = self.entries.len();
        }
        self.trim_history();
        self.version += 1;
        self.version
    }
    /// Fold a destructive step's pixel half into the metadata entry at `idx`.
    /// The engine owns no pixel buffer; `DocumentPixelStore` computes the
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
        for (idx, entry) in old.into_iter().enumerate() {
            let is_layer_pixel = matches!(
                &entry.payload,
                EntryPayload::Pixel { layer_id: l, .. } if l == layer_id
            );
            if is_layer_pixel {
                if idx < old_cursor {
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

    pub fn can_undo(&self) -> bool {
        self.cursor > 0
    }

    pub fn can_redo(&self) -> bool {
        self.cursor < self.entries.len()
    }

    /// The payload kind of the entry the next `undo_*` would consume (the entry
    /// just below the cursor). `None` when there is nothing undoable (empty
    /// history / cursor at 0). Lets a dispatcher route `undo_pixel` vs a
    /// metadata undo unambiguously instead of string-matching labels. NOTE: a
    /// caller driving `undo_pixel` alone must consult this FIRST - `undo_pixel`
    /// refuses to consume a non-pixel tip.
    pub fn tip_payload_kind(&self) -> Option<PayloadKind> {
        if self.cursor == 0 {
            return None;
        }
        self.entries.get(self.cursor - 1).map(|e| e.payload.kind())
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
                group_id: e.group_id,
                origin: "native".to_string(),
                label: e.label.clone(),
                affected_layer_ids: e.affected_layer_ids.clone(),
                version_before: e.version_before,
                version_after: e.version_after,
                memory_cost_bytes: e.memory_cost_bytes,
                payload_kind: Some(e.payload.kind()),
            })
            .collect();
        HistoryQuery {
            cursor: self.cursor as u64,
            last_seq: self.next_seq.saturating_sub(1),
            entries,
        }
    }

    /// Walker-only delta used by the undo/redo arms. The undo/redo walker passes
    /// `new` as the MERGED vector produced by `restore_with_foreign` - i.e. the
    /// exact desired end state (captured entry vector + foreign survivors appended).
    /// The delta is therefore the authoritative final layer vector:
    ///
    /// - FAST PATH: identical membership AND order (pointer-identical Arcs) => empty
    ///   delta. Structural sharing makes this O(n) zip the cheap no-op check.
    /// - otherwise: Remove every layer present in `old` but absent from `new`
    ///   (these are the ids this entry itself introduced; foreign survivors are
    ///   already present in `new` via `restore_with_foreign`, so they are never
    ///   removed - membership safety), then Upsert EVERY layer of `new` in `new`'s
    ///   order. Because the upserts carry `new`'s exact sequence, the host
    ///   reconstructs order from the delta alone - no snapshot re-read, no
    ///   tail-append ambiguity, and a restored/merged layer lands at its SNAPSHOT
    ///   position (not the stack bottom).
    pub(crate) fn diff_walker(old: &LayerSet, new: &LayerSet) -> Vec<LayerChange> {
        // FAST PATH: same membership + same order (Arc-pointer identical) => genuine
        // no-op. A value change (fresh Arc) or a move makes the zip differ, so the
        // full restatement below fires instead.
        if old.0.len() == new.0.len() && old.iter().zip(new.iter()).all(|(a, b)| Arc::ptr_eq(a, b))
        {
            return Vec::new();
        }
        // AUTHORITATIVE FULL-VECTOR DELTA. `new` is the merged end state, so it
        // lists every layer exactly once in final order.
        let new_ids: HashSet<&str> = new.iter().map(|a| a.id.as_str()).collect();
        let mut changes = Vec::new();
        // Remove layers the entry introduced: present in `old` (current) but gone
        // from the merged `new`. What lands in `new` is decided by
        // `restore_with_foreign`, which keeps every current layer the entry is
        // not proven to have created - so this loop only reaches ids the entry
        // itself brought in.
        for o in old.iter() {
            if !new_ids.contains(o.id.as_str()) {
                changes.push(LayerChange::Remove {
                    id: o.id.clone(),
                    resource_id: o.resource_id,
                });
            }
        }
        // Upsert EVERY merged layer in `new`'s order. This restates the full
        // sequence: a reorder, a value undo, a delete-undo, and a merge all carry
        // an ordered upsert of the entire stack, so the host adopts it verbatim.
        for arc in new.iter() {
            changes.push(LayerChange::Upsert {
                layer: arc.as_ref().clone(),
            });
        }
        changes
    }

    /// Diff two layer sets into the ordered change delta applied to the host.
    /// See `diff_walker` for the scoped (walker) variant. `#[cfg(test)]` because
    /// the non-walker contract is pinned only by a unit test in
    /// `document/tests/reorder_history.rs`; production uses `diff_walker` directly.
    #[cfg(test)]
    pub(crate) fn diff(old: &LayerSet, new: &LayerSet) -> Vec<LayerChange> {
        Self::diff_walker(old, new)
    }

    /// Walker-state restore that PRESERVES layers this entry did not create.
    /// Undo/redo restores the entry's captured vector, but layers the host
    /// created since then (a canonical re-push the engine learned through the
    /// mirror) are not part of this entry's own transition - dropping them here
    /// would silently delete live layers from the native set. Result: the
    /// captured order first, survivors appended in current order (a bounded
    /// placement for layers the entry's capture predates).
    ///
    /// `other_side` is the entry's opposite state: on undo that is the post-
    /// state, on redo it is the set the transition destroyed. A native entry
    /// captures both sides at commit time, so `other_side` is authoritative
    /// evidence of which ids THIS entry's transition brought into existence and
    /// a layer that appears only there is not kept as a survivor.
    pub(crate) fn restore_with_foreign(
        current: &LayerSet,
        captured: &LayerSet,
        other_side: &LayerSet,
    ) -> LayerSet {
        let captured_ids: HashSet<&str> = captured.iter().map(|a| a.id.as_str()).collect();
        let other_ids: HashSet<&str> = other_side.iter().map(|a| a.id.as_str()).collect();
        let mut v: Vec<Arc<LayerMeta>> = captured.0.to_vec();
        for arc in current.iter() {
            let id = arc.id.as_str();
            if captured_ids.contains(id) {
                continue;
            }
            // Survivor unless the entry is proven to have brought it in.
            if !other_ids.contains(id) {
                v.push(arc.clone());
            }
        }
        LayerSet(Arc::new(v))
    }
}

#[cfg(test)]
mod tests;
