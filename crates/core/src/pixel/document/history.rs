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
}
