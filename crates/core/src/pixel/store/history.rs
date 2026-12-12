//! History paths on the registry: the cursor, the version, and the unified
//! history stream that the pixel and metadata entries share.

use super::PixelStoreRegistry;
use crate::wire::history::HistoryQuery;

impl PixelStoreRegistry {
    /// Current authoritative history cursor for the document.
    pub fn get_history_cursor(&self, doc_id: &str) -> Option<usize> {
        self.docs.get(doc_id).map(|d| d.history.cursor())
    }

    /// Current `DocumentVersion` for the document.
    pub fn get_history_version(&self, doc_id: &str) -> Option<u64> {
        self.docs.get(doc_id).map(|d| d.history.version())
    }

    /// Read-only view of the document's unified history stream.
    pub fn history_query(&self, doc_id: &str) -> Option<HistoryQuery> {
        self.docs.get(doc_id).map(|d| d.history.history_query())
    }

    /// Rename the history entry at the cursor tip (presentation metadata).
    pub fn set_history_label(&mut self, doc_id: &str, label: &str) -> bool {
        self.docs
            .get_mut(doc_id)
            .is_some_and(|d| d.history.set_history_label(label))
    }
}
