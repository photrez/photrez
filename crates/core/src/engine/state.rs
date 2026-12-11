use super::*;

/// Total history entries kept. The pixel stream keeps its tighter `max_depth`;
/// this outer cap bounds metadata-only commands.
pub(crate) const MAX_HISTORY_ENTRIES: usize = 512;

// HISTORY BOUNDARY: entries store layer METADATA snapshots, never pixel
// buffers. Full pixel snapshots at 4K would be GBs.
#[derive(Debug)]
pub struct DocumentCore {
    pub(crate) version: DocumentVersion,
    pub(crate) next_resource: ResourceId,
    // Structural-sharing layer set: only changed layers get a new Arc, so
    // undo/redo swaps the whole set in O(1).
    pub(crate) layers: LayerSet,
    // History stream: cursor = applied entries (0..=entries.len()), independent
    // from `version` (see C1).
    pub(crate) entries: Vec<HistoryEntry>,
    pub(crate) cursor: usize,
    pub(crate) next_seq: u64,
    pub(crate) max_depth: usize, // Bound the pixel-only history stream (FIFO eviction of the oldest entry).
    pub(crate) max_entries: usize, // Bound metadata/snapshot entries so renames cannot grow the stream forever.
    pub(crate) adapters: Vec<String>, // "native" is implicit and always available
    // External-pending barrier: while Some, the host owes a
    // protocol_history_cursor_commit and every command is rejected until then.
    pub(crate) pending_external: Option<(u64, String)>,
    // Set by the Undo/Redo walker for a `Pixel` entry, then drained by
    // `DocumentPixelStore` right after `apply()`: the engine owns no pixels.
    pub(crate) pending_pixels: Vec<(String, Vec<TilePatch>, Arc<StateNode>)>,
    /// Pixel half of a destructive crop, drained by `DocumentPixelStore` right
    /// after the command. The engine owns no pixels, so it only describes them.
    pub(crate) pending_crop_bake: Option<crate::engine::crop_bake::CropBakePlan>,
    /// Pixel half of a parametric rasterize, drained like `pending_crop_bake`:
    /// the host bitmap that materializes the rasterized layer's buffer.
    pub(crate) pending_rasterize: Option<crate::engine::rasterize_bake::RasterizePlan>,
    /// Pixel half of a basic-adjustment bake, drained like `pending_crop_bake`.
    /// Its before/after pair rides `pixel_deltas`, so undo restores the pixels.
    pub(crate) pending_adjustment_bake: Option<crate::engine::adjustment_bake::ApplyAdjustmentPlan>,
    // Engine-local selection (core document state). It is not an undoable
    // transition: it rides whole-document snapshots and reconciles the shadow.
    pub(crate) selection: Option<SelectionState>,
    // Engine document size. `None` until a canvas-size command or a shadow seed
    // sets it. Unlike the LayerSet, canvas entries snapshot it for undo.
    pub(crate) doc_size: Option<(f64, f64)>,
    // Replica of the persisted content, reconciled with layer edits. `None`
    // until seeded; `incomplete` flags layers the next push must reconstruct.
    pub(crate) replica: Option<PtzReplica>,
    // External REDO steps handed off with no layer restatement. Counted rather
    // than raised: an error would strand the pending-external barrier.
    pub(crate) external_post_state_gaps: u64,
}
impl Default for DocumentCore {
    fn default() -> Self {
        Self {
            version: 0,
            next_resource: 1,
            layers: LayerSet::empty(),
            entries: Vec::new(),
            cursor: 0,
            next_seq: 1,
            max_depth: 50,
            max_entries: MAX_HISTORY_ENTRIES,
            adapters: Vec::new(),
            pending_external: None,
            pending_pixels: Vec::new(),
            pending_crop_bake: None,
            pending_rasterize: None,
            pending_adjustment_bake: None,
            replica: None,
            selection: None,
            doc_size: None,
            external_post_state_gaps: 0,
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
    pub fn snapshot(&self) -> RenderSnapshot {
        RenderSnapshot {
            version: self.version,
            layers: self.layers.iter().map(|a| a.as_ref().clone()).collect(),
            selection: self.selection.clone(),
            width: self.doc_size.map(|(w, _)| w),
            height: self.doc_size.map(|(_, h)| h),
        }
    }

    /// Read the engine document size, if a canvas-size command (or a canonical
    /// shadow seed) has set it.
    pub fn doc_size(&self) -> Option<(f64, f64)> {
        self.doc_size
    }

    /// Borrow the layer set for an O(1) pre-transition capture.
    pub(crate) fn layers(&self) -> &LayerSet {
        &self.layers
    }

    /// Read the current engine selection state, if any.
    pub fn selection(&self) -> Option<&SelectionState> {
        self.selection.as_ref()
    }

    /// Seed the native engine with an initial layer load and align `version` so
    /// the first real command matches. Ids are preserved; only `AddLayer` mints.
    /// No history entry, and only runs on an empty layer set.
    pub fn seed_layers(&mut self, mut layers: Vec<LayerMeta>, version: DocumentVersion) {
        // Never overwrite a populated engine; seeding twice is idempotent.
        if !self.layers.0.is_empty() {
            return;
        }
        // Resolve the adjustment flag now: a down-projected layer carries None
        // ("no opinion"), which would make a later SetAdjustment's pre-state
        // ambiguous and force a mutation between history entries.
        for layer in &mut layers {
            if layer.has_adjustments.is_none() {
                let adjusted = self
                    .replica
                    .as_ref()
                    .and_then(|shadow| shadow.doc.layers.iter().find(|c| c.id == layer.id))
                    .is_some_and(|c| {
                        c.basic_adjustment.is_some() || c.has_adjustments == Some(true)
                    });
                layer.has_adjustments = Some(adjusted);
            }
        }
        self.layers = LayerSet::from_layers(layers);
        self.version = version;
        // Keep the engine-owned resource counter ahead of any resource ids the
        // seeded layers carried, so a later AddLayer never collides with them.
        if let Some(max_res) = self.layers.0.iter().map(|l| l.resource_id).max() {
            self.next_resource = self.next_resource.max(max_res.saturating_add(1));
        }
        // Keep a seeded shadow consistent with the layer set; zero-cost and
        // idempotent when none is seeded.
        self.reconcile_replica();
    }

    /// Store `PtzDocumentContent` and up-project its layers into the native
    /// set, making the engine authoritative for membership and order. A known
    /// id keeps its `resource_id`/`dirty_rect`, an unknown id mints one, and an
    /// id absent from the push is dropped. `doc_size` is never mutated here and
    /// no history entry is created.
    pub fn seed_ptz(&mut self, doc: PtzDocumentContent) {
        let pushed_dims = (doc.width, doc.height);
        // Owner (1): baseline only at document open (engine has no dims yet).
        if self.doc_size.is_none() {
            self.doc_size = Some(pushed_dims);
        }

        // up-project the pushed layer vector into the native set.
        let mut new_layers: Vec<Arc<LayerMeta>> = Vec::with_capacity(doc.layers.len());
        for c in &doc.layers {
            if let Some(pos) = self.layers.position_by_id(&c.id)
                && let Some(engine) = self.layers.get(pos).cloned()
            {
                new_layers.push(Arc::new(project_known_layer(c, &engine)));
            } else {
                let rid = self.next_resource;
                self.next_resource += 1;
                new_layers.push(Arc::new(project_new_layer(c, rid)));
            }
        }
        self.layers = LayerSet(Arc::new(new_layers));
        // Keep `next_resource` ahead of any id the push carried.
        if let Some(max_res) = self.layers.iter().map(|l| l.resource_id).max() {
            self.next_resource = self.next_resource.max(max_res.saturating_add(1));
        }

        // A host-handoff entry's sync: capture the post-sync side so undo/redo
        // can restore layer order. Only an empty slot is filled.
        if self.cursor > 0 {
            let post_sync = self.layers.clone();
            if let EntryPayload::External { after, .. } = &mut self.entries[self.cursor - 1].payload
                && after.is_none()
            {
                *after = Some(post_sync);
            }
        }

        // Unconditional refresh so SelectAll / Invert read fresh dims; the
        // shadow mirrors the push, so this is near-no-op.
        let pushed_selection = doc.selection.clone();
        self.replica = Some(PtzReplica::new(doc));
        self.reconcile_replica();
        // Seed the engine-local selection: readers see the replica's, so
        // InvertSelection must operate on the same rectangle.
        self.set_engine_selection(pushed_selection);
    }

    /// Read the seeded canonical document copy, if one has been stored.
    pub fn ptz_content(&self) -> Option<&PtzDocumentContent> {
        self.replica.as_ref().map(|s| &s.doc)
    }

    /// Whether the shadow is missing engine-minted layers. Sticky until the next
    /// full push; test-only today.
    #[cfg(test)]
    pub(crate) fn replica_incomplete(&self) -> bool {
        self.replica.as_ref().map(|s| s.incomplete).unwrap_or(false)
    }

    /// Reconcile the shadow against the current engine layer set by reference
    /// (no per-layer clone). Zero-cost when no shadow is seeded.
    pub(crate) fn reconcile_replica(&mut self) {
        if let Some(shadow) = &mut self.replica {
            shadow.reconcile(self.layers.iter().map(|a| a.as_ref()));
        }
    }

    /// Mutable access to the shadow for tests that drive `reconcile` directly.
    #[cfg(test)]
    pub(crate) fn replica_mut(&mut self) -> Option<&mut PtzReplica> {
        self.replica.as_mut()
    }

    /// Per-`Arc<LayerMeta>` slack in the byte estimate: control block plus
    /// allocator rounding.
    const PER_LAYER_SLACK_BYTES: u64 = 64;

    /// Cheap per-layer byte estimate for memory-cost accounting: O(1), no
    /// allocation or serialization.
    pub(crate) fn estimate_layer_meta_bytes(layer: &LayerMeta) -> u64 {
        // Struct size + string bytes + per-Arc slack. It under-counts exact RSS
        // but is a stable, cheap bound for the history memory model.
        (std::mem::size_of::<LayerMeta>() as u64)
            + (layer.id.len() as u64)
            + (layer.name.len() as u64)
            + Self::PER_LAYER_SLACK_BYTES
    }

    /// Retained bytes for one entry: each unique `Arc<LayerMeta>` counted once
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
                    layer_bytes += Self::estimate_layer_meta_bytes(arc.as_ref());
                }
            }
        }
        // Each unique Arc pointer also occupies a slot in a set's backing Vec
        // (up to 2 across before/after) plus the two Arc<Vec> wrappers.
        let ptr_slots = unique_count * 2 * (std::mem::size_of::<Arc<LayerMeta>>() as u64);
        let wrappers = 2 * (std::mem::size_of::<Arc<Vec<Arc<LayerMeta>>>>() as u64);
        layer_bytes + ptr_slots + wrappers
    }
}
