// History stream payload types: the per-entry payload and the entry record.
// The payload-kind discriminant lives in `wire::history` (it is a wire type,
// and the wire layer must not import the document engine). The cursor methods
// that build and walk these live in the parent `engine::history` module.

use crate::engine::layer_set::LayerSet;
use crate::raster::state_node::StateNode;
use crate::wire::command::DocumentVersion;
use crate::wire::history::PayloadKind;
use std::sync::Arc;

/// One layer's pixel state change carried inside a metadata entry.
///
/// A destructive operation (crop with pixel baking) changes both layer
/// metadata and pixels. The stream stores singleton entries only, so the pixel
/// half is folded into the metadata entry itself: one command, one history
/// step, one undo. `before` is the state the entry returns to on undo, `after`
/// the state it moves to on redo.
#[derive(Debug)]
pub(crate) struct PixelDelta {
    pub layer_id: String,
    pub before: Arc<StateNode>,
    pub after: Arc<StateNode>,
}

// `EntryPayload`/`HistoryEntry` intentionally do NOT derive Clone.
// `Pixel` payloads hold `Arc<StateNode>` (sharing is via `Arc`, never a value
// clone). They DO derive Debug (DocumentCore derives Debug, which requires it).
#[derive(Debug)]
pub(crate) enum EntryPayload {
    // Native metadata transition: before/after layer sets. Stored as
    // structural-sharing `LayerSet`s (Arc<Vec<Arc<LayerMeta>>>) so unchanged
    // layers SHARE pointers and undo/redo is an O(1) Arc swap (mirrors the
    // `Pixel` path's `Arc<StateNode>` COW).
    Native {
        before: LayerSet,
        after: LayerSet,
        // Document-size (canvas width/height) undo state for the Crop Canvas /
        // Apply Crop / Resize Canvas arms. The engine keeps `doc_size` as separate
        // state from the LayerSet, so a plain LayerSet swap does NOT restore it;
        // these capture the pre/post document size so undo/redo of a canvas arm
        // restores both the layer transforms AND the document dimensions. Core-
        // local (no serde) - never crosses the wire. `begin_forward` captures the
        // then-current `doc_size` for EVERY `Native` entry (not just the canvas
        // arms), and the apply() walker unconditionally writes it back on
        // undo/redo. Non-canvas arms never mutate `doc_size`, so restoring the
        // captured (unchanged) value is a harmless no-op rather than a special
        // case.
        doc_size_before: Option<(f64, f64)>,
        doc_size_after: Option<(f64, f64)>,
        // Pixel half of the same step, for destructive arms that bake pixels
        // (Apply Crop with `delete_cropped_pixels`). Empty for every metadata-
        // only arm. Filled by `attach_pixel_deltas` right after the arm runs,
        // because the pixel buffers live in `DocumentPixelStore`, not in the
        // engine.
        pixel_deltas: Vec<PixelDelta>,
    },
    // Native pixel-history entry. Carries before/after pixel states as
    // immutable `Arc<StateNode>`s (COW tile blocks shared across states). The
    // metadata-level `DocumentCore` is reused as the SINGLE authoritative
    // history cursor. On undo/redo the stored `Arc<StateNode>` is materialized
    // back into the tile-patch form the host surface expects.
    Pixel {
        layer_id: String,
        before: Arc<StateNode>,
        after: Arc<StateNode>,
    },
}

#[derive(Debug)]
pub(crate) struct HistoryEntry {
    pub seq: u64,
    pub group_id: u64,
    pub label: String,
    pub affected_layer_ids: Vec<String>,
    pub version_before: DocumentVersion,
    pub version_after: DocumentVersion,
    pub memory_cost_bytes: u64,
    pub payload: EntryPayload,
}

impl EntryPayload {
    /// The logical kind of this payload (used for unambiguous dispatch routing).
    pub fn kind(&self) -> PayloadKind {
        match self {
            EntryPayload::Native { .. } => PayloadKind::Metadata,
            EntryPayload::Pixel { .. } => PayloadKind::Pixel,
        }
    }
}
