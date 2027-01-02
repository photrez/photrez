//! History paths on the document owner: the cursor, the version, and the
//! unified history stream that the pixel and metadata entries share.

use super::Document;
use crate::wire::history::HistoryQuery;

impl Document {
    /// Current authoritative history cursor for the document.
    pub fn history_cursor(&self) -> usize {
        self.history.cursor()
    }

    /// Current `DocumentVersion` for the document.
    pub fn history_version(&self) -> u64 {
        self.history.version()
    }

    /// Read-only view of the document's unified history stream.
    pub fn history_query(&self) -> HistoryQuery {
        self.history.history_query()
    }

    /// Rename the history entry at the cursor tip (presentation metadata).
    pub fn set_history_label(&mut self, label: &str) -> bool {
        self.history.set_history_label(label)
    }

    /// Set the pixel-history depth and evict down to it immediately.
    pub fn set_max_depth(&mut self, depth: usize) {
        self.history.set_max_depth(depth);
        self.gc_unreachable_layers();
    }

    /// Retained pixel bytes of the history stream, de-duplicated by tile
    /// identity across every retained entry.
    pub fn history_bytes(&self) -> u64 {
        self.history.history_bytes()
    }

    /// Cheap upper-bound estimate of the retained history bytes.
    pub fn approximate_history_bytes(&self) -> u64 {
        self.history.approximate_history_bytes()
    }

    /// Evict the oldest history entries until the retained pixel bytes fit
    /// `budget`.
    pub fn trim_to_byte_budget(&mut self, budget: u64) {
        self.history.trim_to_byte_budget(budget);
        self.gc_unreachable_layers();
    }

    pub fn coalesce_native_entries(&mut self, count: usize, label: &str) -> bool {
        use crate::engine::history::{EntryPayload, HistoryEntry};
        if count < 2
            || self.history.cursor < count
            || self.history.entries.len() != self.history.cursor
        {
            return false;
        }
        let start = self.history.cursor - count;
        let all_native = self.history.entries[start..self.history.cursor]
            .iter()
            .all(|entry| {
                matches!(
                    &entry.payload,
                    EntryPayload::Native {
                        pixel_deltas,
                        mask_deltas,
                        ..
                    } if pixel_deltas.is_empty() && mask_deltas.is_empty()
                )
            });
        if !all_native {
            return false;
        }
        let mut drained = self.history.entries.drain(start..self.history.cursor);
        let Some(first) = drained.next() else {
            return false;
        };
        let Some(last) = drained.next_back() else {
            return false;
        };
        drop(drained);
        let (
            EntryPayload::Native {
                before,
                doc_size_before,
                ..
            },
            EntryPayload::Native {
                after,
                doc_size_after,
                ..
            },
        ) = (first.payload, last.payload)
        else {
            return false;
        };
        self.history.entries.push(HistoryEntry {
            seq: last.seq,
            label: label.to_owned(),
            memory_cost_bytes: 0,
            payload: EntryPayload::Native {
                before,
                after,
                doc_size_before,
                doc_size_after,
                pixel_deltas: Vec::new(),
                mask_deltas: Vec::new(),
            },
        });
        self.history.cursor = start + 1;
        true
    }
}
