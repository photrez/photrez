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

struct CachedBuffer {
    bytes: Arc<Vec<u8>>,
    size: u64,
    last_used: u64,
}

pub(crate) struct ViewportCache {
    entries: HashMap<ViewportKey, CachedBuffer>,
    bytes: u64,
    max_bytes: u64,
    clock: u64,
}

impl Default for ViewportCache {
    fn default() -> Self {
        Self {
            entries: HashMap::new(),
            bytes: 0,
            max_bytes: u64::MAX,
            clock: 0,
        }
    }
}

impl ViewportCache {
    /// Bytes held by the cached buffers.
    pub(crate) fn bytes(&self) -> u64 {
        self.bytes
    }

    /// Re-bound the cache and evict the least recently used buffers down to
    /// it.
    pub(crate) fn set_max_bytes(&mut self, max_bytes: u64) {
        self.max_bytes = max_bytes;
        self.trim();
    }

    /// Drop every buffer; the configured maximum stays.
    pub(crate) fn clear(&mut self) {
        self.entries.clear();
        self.bytes = 0;
    }

    fn trim(&mut self) {
        while self.bytes > self.max_bytes {
            let Some(oldest) = self
                .entries
                .iter()
                .min_by_key(|(_, entry)| entry.last_used)
                .map(|(key, _)| key.clone())
            else {
                break;
            };
            if let Some(entry) = self.entries.remove(&oldest) {
                self.bytes -= entry.size;
            }
        }
    }

    /// Drop every buffer for a document that closed, was replaced, or stepped
    /// its history: its layer epochs can repeat and its pixels are gone.
    pub(crate) fn evict_document(&mut self, doc_id: &str) {
        self.retain(|key| key.doc_id != doc_id);
    }

    /// Drop one layer's buffers after the layer was deleted.
    pub(crate) fn evict_layer(&mut self, doc_id: &str, layer_id: &str) {
        self.retain(|key| !(key.doc_id == doc_id && key.layer_id == layer_id));
    }

    fn retain(&mut self, keep: impl Fn(&ViewportKey) -> bool) {
        self.entries.retain(|key, entry| {
            let keep = keep(key);
            if !keep {
                self.bytes -= entry.size;
            }
            keep
        });
    }

    /// The downsampled buffer for one layer at one display scale. `build` runs
    /// only on a miss; a hit costs one Arc clone and refreshes its LRU place.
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
        self.clock += 1;
        if let Some(entry) = self.entries.get_mut(&key) {
            entry.last_used = self.clock;
            return Some(Arc::clone(&entry.bytes));
        }
        let bytes = Arc::new(build()?);
        // One live scale per layer: an epoch or scale change retires the old
        // buffer instead of growing the cache for the whole session.
        self.retain(|other| !(other.doc_id == doc_id && other.layer_id == layer_id));
        let size = bytes.len() as u64;
        self.bytes += size;
        self.entries.insert(
            key,
            CachedBuffer {
                bytes: Arc::clone(&bytes),
                size,
                last_used: self.clock,
            },
        );
        self.trim();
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
    fn the_byte_lru_evicts_the_least_recently_used_buffer() {
        let mut cache = ViewportCache::default();
        cache.set_max_bytes(128);
        cache.layer("doc", "a", 1, 4, 4, || Some(vec![1; 4 * 4 * 4]));
        cache.layer("doc", "b", 1, 4, 4, || Some(vec![2; 4 * 4 * 4]));
        // Touch `a` so `b` is the least recently used.
        assert!(cache.layer("doc", "a", 1, 4, 4, || None).is_some());
        cache.layer("doc", "c", 1, 4, 4, || Some(vec![3; 4 * 4 * 4]));
        assert_eq!(cache.bytes(), 128);
        assert!(cache.layer("doc", "b", 1, 4, 4, || None).is_none());
        assert!(cache.layer("doc", "a", 1, 4, 4, || None).is_some());
        assert!(cache.layer("doc", "c", 1, 4, 4, || None).is_some());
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
