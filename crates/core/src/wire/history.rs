// History view types: the typed payload discriminant and the history DTOs the
// host reads. They live in `wire` so the wire layer stays independent of the
// document engine (no `wire -> document` edge).

use crate::wire::command::DocumentVersion;

/// Typed discriminant of a payload, so a dispatcher can route a pixel step from
/// a metadata step without string-matching labels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PayloadKind {
    /// Row-major/storage pixel entry (handled by `undo_pixel`/`redo_pixel`).
    Pixel,
    /// Native metadata (`PtzLayer`) payload (handled by the walker).
    Metadata,
}

#[derive(Debug, Clone, PartialEq)]
pub struct HistoryEntryView {
    pub seq: u64,
    pub label: String,
    pub affected_layer_ids: Vec<String>,
    pub version_before: DocumentVersion,
    pub version_after: DocumentVersion,
    pub memory_cost_bytes: u64,
    pub payload_kind: Option<PayloadKind>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct HistoryQuery {
    pub cursor: u64,
    /// Seq of the entry whose after-state is the floor at cursor 0. `None`
    /// means the original document base is still the floor.
    pub floor_seq: Option<u64>,
    pub entries: Vec<HistoryEntryView>,
}
