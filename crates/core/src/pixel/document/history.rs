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
}
