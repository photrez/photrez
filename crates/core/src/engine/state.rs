use super::*;

/// Total history entries kept. The pixel stream keeps its tighter `max_depth`;
/// this outer cap bounds metadata-only commands.
pub(crate) const MAX_HISTORY_ENTRIES: usize = 512;

/// Document identity carried beside the layer list.
#[derive(Debug, Clone, Default)]
pub(crate) struct DocumentMeta {
    pub id: String,
    pub name: String,
}

// HISTORY BOUNDARY: entries store layer snapshots, never pixel buffers. Full
// pixel snapshots at 4K would be GBs; the layer set shares `Arc`s instead.
#[derive(Debug)]
pub struct DocumentCore {
    pub(crate) version: DocumentVersion,
    pub(crate) next_resource: ResourceId,
    // Structural-sharing layer set: only changed layers get a new Arc, so
    // undo/redo swaps the whole set in O(1).
    pub(crate) layers: LayerSet,
    // Identity of the live document. The layers carry the rest of the content.
    pub(crate) doc_meta: DocumentMeta,
    // History stream: cursor = applied entries (0..=entries.len()), independent
    // from `version` (see C1).
    pub(crate) entries: Vec<HistoryEntry>,
    pub(crate) cursor: usize,
    /// Seq of the entry whose after-state is the floor at cursor 0. `None`
    /// means the original document base is still the floor.
    pub(crate) history_floor: Option<u64>,
    pub(crate) next_seq: u64,
    pub(crate) max_depth: usize, // Bound the pixel-only history stream (FIFO eviction of the oldest entry).
    pub(crate) max_entries: usize, // Bound metadata entries so renames cannot grow the stream forever.
    // Set by the Undo/Redo walker for a `Pixel` entry, then drained by
    // `Document` right after `apply()`: the engine owns no pixels.
    pub(crate) pending_pixels: Vec<(String, Vec<TilePatch>, Arc<StateNode>)>,
    /// Pixel half of a destructive crop, drained by `Document` right
    /// after the command. The engine owns no pixels, so it only describes them.
    pub(crate) pending_crop_bake: Option<crate::engine::crop_bake::CropBakePlan>,
    /// Pixel half of a canvas rotate/flip, drained like `pending_crop_bake`.
    pub(crate) pending_canvas_transform:
        Option<crate::engine::canvas_transform::CanvasTransformPlan>,
    /// Pixel half of a parametric rasterize, drained like `pending_crop_bake`:
    /// the host bitmap that materializes the rasterized layer's buffer.
    pub(crate) pending_rasterize: Option<crate::engine::rasterize_bake::RasterizePlan>,
    /// Pixel half of a basic-adjustment bake, drained like `pending_crop_bake`.
    /// Its before/after pair rides `pixel_deltas`, so undo restores the pixels.
    pub(crate) pending_adjustment_bake: Option<crate::engine::adjustment_bake::ApplyAdjustmentPlan>,
    // Engine-local selection (core document state). It is not an undoable
    // transition: it rides whole-document snapshots.
    pub(crate) selection: Option<SelectionState>,
    // Engine document size. `None` until a canvas-size command or a seed sets
    // it. Canvas entries snapshot it for undo.
    pub(crate) doc_size: Option<(f64, f64)>,
}
impl Default for DocumentCore {
    fn default() -> Self {
        Self {
            version: 0,
            next_resource: 1,
            layers: LayerSet::empty(),
            doc_meta: DocumentMeta::default(),
            entries: Vec::new(),
            cursor: 0,
            history_floor: None,
            next_seq: 1,
            max_depth: 50,
            max_entries: MAX_HISTORY_ENTRIES,
            pending_pixels: Vec::new(),
            pending_crop_bake: None,
            pending_canvas_transform: None,
            pending_rasterize: None,
            pending_adjustment_bake: None,
            selection: None,
            doc_size: None,
        }
    }
}
impl DocumentCore {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn version(&self) -> DocumentVersion {
        self.version
    }

    /// Borrow the live document without cloning its layer list.
    pub fn view(&self) -> DocumentView<'_> {
        let (width, height) = self.doc_size.unwrap_or((0.0, 0.0));
        DocumentView {
            id: &self.doc_meta.id,
            name: &self.doc_meta.name,
            width,
            height,
            layers: self.layers.as_slice(),
            selection: self.selection.as_ref(),
        }
    }

    /// The shared layer pointers in document order.
    pub fn layers(&self) -> &[Arc<PtzLayer>] {
        self.layers.as_slice()
    }

    /// Read the engine document size, if a canvas-size command (or a seed) has
    /// set it.
    pub fn doc_size(&self) -> Option<(f64, f64)> {
        self.doc_size
    }

    /// Read the current engine selection state, if any.
    #[cfg(test)]
    pub fn selection(&self) -> Option<&SelectionState> {
        self.selection.as_ref()
    }

    /// Replace the engine document from persisted content. Layers are stored
    /// verbatim; a layer without a pixel-resource token gets one minted. No
    /// history entry is created.
    pub fn seed_ptz(&mut self, doc: PtzDocumentContent) {
        let PtzDocumentContent {
            id,
            name,
            width,
            height,
            layers,
            selection,
        } = doc;
        // Owner (1): baseline only at document open (engine has no dims yet).
        if self.doc_size.is_none() {
            self.doc_size = Some((width, height));
        }
        self.doc_meta = DocumentMeta { id, name };
        // Read supplied tokens first, so minting never reuses one of them.
        let mut used: HashSet<ResourceId> = layers.iter().filter_map(|l| l.resource_id).collect();
        if let Some(max_res) = used.iter().copied().max() {
            self.next_resource = self.next_resource.max(max_res.saturating_add(1));
        }
        let mut arcs = Vec::with_capacity(layers.len());
        for mut layer in layers {
            if layer.resource_id.is_none() {
                let rid = self.mint_resource(&used);
                used.insert(rid);
                layer.resource_id = Some(rid);
            }
            arcs.push(Arc::new(layer));
        }
        self.layers = LayerSet::from_arcs(arcs);
        self.selection = selection;
    }

    /// Mint a token the given set does not use. The frontier normally supplies
    /// it; when the range is exhausted the search wraps and skips occupied
    /// tokens, so a crafted seed cannot force a duplicate.
    pub(crate) fn mint_resource(&mut self, used: &HashSet<ResourceId>) -> ResourceId {
        let mut candidate = self.next_resource.max(1);
        while used.contains(&candidate) {
            candidate = candidate.checked_add(1).unwrap_or(1);
        }
        self.next_resource = candidate.checked_add(1).unwrap_or(1);
        candidate
    }

    /// Per-`Arc<PtzLayer>` slack in the byte estimate: control block plus
    /// allocator rounding.
    const PER_LAYER_SLACK_BYTES: u64 = 64;

    /// Cheap per-layer byte estimate for memory-cost accounting: O(1), no
    /// allocation or serialization.
    pub(crate) fn estimate_layer_bytes(layer: &PtzLayer) -> u64 {
        // Struct size + string bytes + per-Arc slack. It under-counts exact RSS
        // but is a stable, cheap bound for the history memory model.
        (std::mem::size_of::<PtzLayer>() as u64)
            + (layer.id.len() as u64)
            + (layer.name.len() as u64)
            + Self::PER_LAYER_SLACK_BYTES
    }

    /// Retained bytes for one entry: each unique `Arc<PtzLayer>` counted once
    /// by pointer identity, plus both set structures. O(n), not an RSS measure.
    pub(crate) fn estimate_native_entry_cost(before: &LayerSet, after: &LayerSet) -> u64 {
        let mut seen: HashSet<usize> = HashSet::with_capacity(after.0.len());
        let mut layer_bytes: u64 = 0;
        let mut unique_count: u64 = 0;
        for set in [before, after] {
            for arc in set.iter() {
                // A shared (unchanged) layer appears in BOTH sets as the same
                // Arc pointer, so the pointer-identity insert counts it once.
                if seen.insert(Arc::as_ptr(arc) as usize) {
                    unique_count += 1;
                    layer_bytes += Self::estimate_layer_bytes(arc.as_ref());
                }
            }
        }
        // Each unique Arc pointer also occupies a slot in a set's backing Vec
        // (up to 2 across before/after) plus the two Arc<Vec> wrappers.
        let ptr_slots = unique_count * 2 * (std::mem::size_of::<Arc<PtzLayer>>() as u64);
        let wrappers = 2 * (std::mem::size_of::<Arc<Vec<Arc<PtzLayer>>>>() as u64);
        layer_bytes + ptr_slots + wrappers
    }
}
