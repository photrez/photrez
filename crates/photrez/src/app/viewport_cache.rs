//! One epoch-keyed cache for the downsampled layer buffers that transform and
//! slider previews composite from.
//!
//! A drag keeps its overlays separate from these buffers: starting or ending a
//! gesture drops only the painted patches, so a layer is downsampled again
//! only when its pixels or the display scale actually changed.

use std::collections::HashMap;
use std::sync::Arc;

use photrez_core::raster::layer::PixelLayer;

#[derive(Clone, PartialEq, Eq, Hash)]
struct ViewportKey {
    doc_id: String,
    layer_id: String,
    pixel_epoch: u64,
    scaled_w: u32,
    scaled_h: u32,
}

#[derive(Default)]
pub(crate) struct ViewportCache {
    entries: HashMap<ViewportKey, Arc<Vec<u8>>>,
}

impl ViewportCache {
    /// The downsampled buffer for one layer at one display scale. `build` runs
    /// only on a miss; a hit costs one Arc clone.
    /// Drop every buffer for a document that closed, was replaced, or stepped
    /// its history: its layer epochs can repeat and its pixels are gone.
    pub(crate) fn evict_document(&mut self, doc_id: &str) {
        self.entries.retain(|key, _| key.doc_id != doc_id);
    }

    /// Drop one layer's buffers after the layer was deleted.
    pub(crate) fn evict_layer(&mut self, doc_id: &str, layer_id: &str) {
        self.entries
            .retain(|key, _| !(key.doc_id == doc_id && key.layer_id == layer_id));
    }

    pub(crate) fn layer(
        &mut self,
        doc_id: &str,
        layer_id: &str,
        pixel_epoch: u64,
        scaled_w: u32,
        scaled_h: u32,
        build: impl FnOnce() -> Option<Vec<u8>>,
    ) -> Option<Arc<Vec<u8>>> {
        let key = ViewportKey {
            doc_id: doc_id.to_string(),
            layer_id: layer_id.to_string(),
            pixel_epoch,
            scaled_w,
            scaled_h,
        };
        if let Some(bytes) = self.entries.get(&key) {
            return Some(Arc::clone(bytes));
        }
        let bytes = Arc::new(build()?);
        // One live scale per layer: an epoch or scale change retires the old
        // buffer instead of growing the cache for the whole session.
        self.entries
            .retain(|other, _| !(other.doc_id == doc_id && other.layer_id == layer_id));
        self.entries.insert(key, Arc::clone(&bytes));
        Some(bytes)
    }
}

/// Downsample one canonical layer for the ViewportCache. Returns the scaled
/// dimensions with the cached bytes. The sparse grid is read in place, so a
/// large layer never materializes row-major just to be scaled.
pub(crate) fn cached_layer(
    cache: &mut ViewportCache,
    doc_id: &str,
    layer_id: &str,
    pixel_epoch: u64,
    layer: &PixelLayer,
    scale: f64,
) -> Option<(u32, u32, Arc<Vec<u8>>)> {
    let (pw, ph) = (layer.width, layer.height);
    if pw == 0 || ph == 0 {
        let bytes = cache.layer(doc_id, layer_id, pixel_epoch, 0, 0, || Some(Vec::new()))?;
        return Some((0, 0, bytes));
    }
    let scaled_pw = ((pw as f64 * scale).round().max(1.0)) as u32;
    let scaled_ph = ((ph as f64 * scale).round().max(1.0)) as u32;
    let bytes = cache.layer(doc_id, layer_id, pixel_epoch, scaled_pw, scaled_ph, || {
        if scaled_pw == pw && scaled_ph == ph {
            return Some(layer.to_row_major());
        }
        crate::input_policy::downsample_premultiplied_tiles(
            layer.grid(),
            scaled_pw as usize,
            scaled_ph as usize,
        )
        .ok()
    })?;
    Some((scaled_pw, scaled_ph, bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hit_reuses_the_buffer_and_a_new_epoch_rebuilds() {
        let mut cache = ViewportCache::default();
        let mut builds = 0;
        let first = cache
            .layer("doc", "layer", 1, 64, 32, || {
                builds += 1;
                Some(vec![7; 64 * 32 * 4])
            })
            .expect("first build");
        let again = cache
            .layer("doc", "layer", 1, 64, 32, || {
                builds += 1;
                Some(vec![9; 64 * 32 * 4])
            })
            .expect("cache hit");
        assert_eq!(builds, 1, "the same key must not rebuild");
        assert!(Arc::ptr_eq(&first, &again));
        let next_epoch = cache
            .layer("doc", "layer", 2, 64, 32, || {
                builds += 1;
                Some(vec![8; 64 * 32 * 4])
            })
            .expect("epoch changed");
        assert_eq!(builds, 2);
        assert!(!Arc::ptr_eq(&first, &next_epoch));
        let next_scale = cache
            .layer("doc", "layer", 2, 32, 16, || {
                builds += 1;
                Some(vec![8; 32 * 16 * 4])
            })
            .expect("scale changed");
        assert_eq!(builds, 3);
        assert!(!Arc::ptr_eq(&next_epoch, &next_scale));
    }

    #[test]
    fn evicting_a_document_drops_only_its_buffers() {
        let mut cache = ViewportCache::default();
        cache.layer("doc", "a", 1, 8, 8, || Some(vec![1; 8 * 8 * 4]));
        cache.layer("other", "a", 1, 8, 8, || Some(vec![2; 8 * 8 * 4]));
        cache.evict_document("doc");
        assert!(
            cache.layer("doc", "a", 1, 8, 8, || None).is_none(),
            "the evicted document rebuilds on the next miss"
        );
        assert!(
            cache.layer("other", "a", 1, 8, 8, || None).is_some(),
            "another document keeps its buffer"
        );
    }

    #[test]
    fn evicting_a_layer_drops_only_its_buffer() {
        let mut cache = ViewportCache::default();
        cache.layer("doc", "a", 1, 8, 8, || Some(vec![1; 8 * 8 * 4]));
        cache.layer("doc", "b", 1, 8, 8, || Some(vec![2; 8 * 8 * 4]));
        cache.evict_layer("doc", "a");
        assert!(cache.layer("doc", "a", 1, 8, 8, || None).is_none());
        assert!(cache.layer("doc", "b", 1, 8, 8, || None).is_some());
    }

    #[test]
    fn a_layer_keeps_one_scale_and_other_layers_stay_cached() {
        let mut cache = ViewportCache::default();
        cache.layer("doc", "a", 1, 8, 8, || Some(vec![1; 8 * 8 * 4]));
        cache.layer("doc", "b", 1, 8, 8, || Some(vec![2; 8 * 8 * 4]));
        cache.layer("doc", "a", 1, 4, 4, || Some(vec![3; 4 * 4 * 4]));
        let other = cache.layer("doc", "b", 1, 8, 8, || None);
        assert!(other.is_some(), "the other layer's entry survives");
        let old_scale = cache.layer("doc", "a", 1, 8, 8, || None);
        assert!(
            old_scale.is_none(),
            "the old scale of the same layer is gone"
        );
    }

    #[test]
    fn a_scaled_layer_reads_mips_without_changing_the_canonical_bytes() {
        let (w, h) = (512u32, 512u32);
        let bytes: Vec<u8> = (0..(w * h * 4) as usize).map(|i| (i % 251) as u8).collect();
        let layer = PixelLayer::new(w, h, bytes);
        let canonical = layer.grid().allocated_bytes();
        let mut cache = ViewportCache::default();
        let (scaled_w, scaled_h, out) =
            cached_layer(&mut cache, "doc", "layer", 0, &layer, 0.25).expect("scaled layer");
        assert_eq!((scaled_w, scaled_h), (128, 128));
        assert_eq!(out.len(), 128 * 128 * 4);
        assert!(layer.grid().mip_bytes() > 0, "the preview built mips");
        assert_eq!(
            layer.grid().allocated_bytes(),
            canonical,
            "mips are display bytes, not canonical bytes"
        );
    }
}
