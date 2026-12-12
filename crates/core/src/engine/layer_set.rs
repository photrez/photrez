// Document-owned layer state: the structural-sharing `LayerSet` over the
// document-owned `PtzLayer` value. The set is the undo/redo substrate:
// unchanged layers SHARE their `Arc` pointer across a before/after pair, so a
// history swap is an O(1) `Arc` clone.
//
// `PtzLayer` values are treated as immutable: editing a layer produces a NEW
// value via COW, never an in-place mutation of a shared one (this mirrors the
// `StateNode`/`TileBlock` COW convention).

use crate::document::content::PtzLayer;
use std::sync::Arc;

/// Structural-sharing snapshot of the layer list. The backing `Vec` is
/// heap-allocated and only ever replaced wholesale (never mutated in place);
/// each element is an `Arc<PtzLayer>` so layers that did NOT change between a
/// before/after transition SHARE the same pointer. Building a new `LayerSet`
/// after a change is O(changed) deep work + O(n) cheap pointer copies; undo/redo
/// swap `self.layers = before.clone()` in O(1) because a `LayerSet` is itself an
/// `Arc` (clone bumps the refcount only).
#[derive(Debug, Clone)]
pub(crate) struct LayerSet(pub(crate) Arc<Vec<Arc<PtzLayer>>>);

impl LayerSet {
    pub(crate) fn empty() -> Self {
        Self(Arc::new(Vec::new()))
    }

    /// The shared layer pointers as a plain slice.
    pub(crate) fn as_slice(&self) -> &[Arc<PtzLayer>] {
        self.0.as_slice()
    }

    /// Immutable access to the layer at `i`.
    pub(crate) fn get(&self, i: usize) -> Option<&PtzLayer> {
        self.0.get(i).map(|a| a.as_ref())
    }

    /// Iterate the shared `Arc<PtzLayer>` pointers (unchanged layers are
    /// identified by pointer identity across two sets).
    pub(crate) fn iter(&self) -> std::slice::Iter<'_, Arc<PtzLayer>> {
        self.0.iter()
    }

    pub(crate) fn position_by_id(&self, id: &str) -> Option<usize> {
        self.0.iter().position(|l| l.id == id)
    }

    // ── COW builders ─────────────────────────────────────────────
    // Each returns a NEW set sharing the untouched `Arc<PtzLayer>` pointers;
    // only the vector of pointers is copied (O(n) refcount bumps, no deep clone
    // of unchanged layer data).
    pub(crate) fn pushed(&self, layer: PtzLayer) -> Self {
        let mut v = self.0.as_ref().clone();
        v.push(Arc::new(layer));
        Self(Arc::new(v))
    }

    pub(crate) fn replaced(&self, i: usize, layer: PtzLayer) -> Self {
        let mut v = self.0.as_ref().clone();
        v[i] = Arc::new(layer);
        Self(Arc::new(v))
    }

    pub(crate) fn removed(&self, i: usize) -> Self {
        let mut v = self.0.as_ref().clone();
        v.remove(i);
        Self(Arc::new(v))
    }

    /// Insert at `index` (clamped to `0..=len`), preserving the shared
    /// pointers of every untouched layer (only the inserted layer is fresh).
    pub(crate) fn insert_at(&self, layer: PtzLayer, index: usize) -> Self {
        let mut v = self.0.as_ref().clone();
        let idx = index.min(v.len());
        v.insert(idx, Arc::new(layer));
        Self(Arc::new(v))
    }

    /// Build a `LayerSet` from an explicit list of layers. Ids are taken
    /// verbatim: the caller owns id assignment upstream.
    pub(crate) fn from_layers(layers: Vec<PtzLayer>) -> Self {
        Self(Arc::new(layers.into_iter().map(Arc::new).collect()))
    }

    /// Build from already-shared pointers.
    pub(crate) fn from_arcs(layers: Vec<Arc<PtzLayer>>) -> Self {
        Self(Arc::new(layers))
    }
}
