// History view DTOs the host reads, kept in `wire` with no `wire -> document` edge.

#[derive(Debug, Clone, PartialEq)]
pub struct HistoryEntryView {
    pub seq: u64,
    pub label: String,
    pub memory_cost_bytes: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct HistoryQuery {
    pub cursor: u64,
    /// Seq of the entry whose after-state is the floor at cursor 0. `None`
    /// means the original document base is still the floor.
    pub floor_seq: Option<u64>,
    pub entries: Vec<HistoryEntryView>,
}
