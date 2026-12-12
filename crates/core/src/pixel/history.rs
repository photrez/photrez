//! Read-only depth reports for a document's unified pixel history.

/// Read-only depth report for one document's unified history stream, as returned
/// by `PixelStoreRegistry::get_history_depth`. Carries no pixel bytes.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct HistoryDepth {
    /// Stream length (entries recorded, both branches included).
    pub total_depth: usize,
    /// Entries behind the cursor (undoable steps).
    pub undo_depth: usize,
    /// Entries ahead of the cursor (redoable steps).
    pub redo_depth: usize,
    /// Sorted, de-duplicated union of `affected_layer_ids` over the whole stream.
    pub affected_layer_ids: Vec<String>,
}
