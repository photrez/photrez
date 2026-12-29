//! Slice bookkeeping for the persistent tile pool.
//!
//! This module is pure safe Rust: it owns the least-recently-used order, the
//! slice assignments and the indirection-map contents. The backend only
//! uploads bytes into the slices it returns.

use std::collections::HashMap;

/// Marker for a blank or unloaded tile in an indirection map.
pub const BLANK_SLICE: u16 = 0xFFFF;

/// Identity of one cached tile. The key never contains adjustment, opacity or
/// any other render parameter: those change the constant buffer, not the
/// pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TileKey {
    pub layer: u64,
    pub block: u64,
    pub lod: u32,
    pub tx: u32,
    pub ty: u32,
}

/// What [`TilePool::acquire`] decided.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Resident {
    /// Already in a slice; no upload needed.
    Hit(u32),
    /// Assigned to a slice; the caller must upload the tile bytes.
    Upload(u32),
}

struct Entry {
    slice: u32,
    last_used: u64,
}

/// Fixed-capacity least-recently-used pool of texture-array slices.
pub struct TilePool {
    capacity: u32,
    entries: HashMap<TileKey, Entry>,
    free: Vec<u32>,
    clock: u64,
    hits: u64,
    misses: u64,
    evictions: u64,
}

impl TilePool {
    pub fn new(capacity: u32) -> Self {
        let capacity = capacity.max(1);
        Self {
            capacity,
            entries: HashMap::new(),
            free: (0..capacity).rev().collect(),
            clock: 0,
            hits: 0,
            misses: 0,
            evictions: 0,
        }
    }

    pub fn capacity(&self) -> u32 {
        self.capacity
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn hits(&self) -> u64 {
        self.hits
    }

    pub fn misses(&self) -> u64 {
        self.misses
    }

    pub fn evictions(&self) -> u64 {
        self.evictions
    }

    /// Touch `key` without inserting, returning its slice.
    pub fn get(&mut self, key: &TileKey) -> Option<u32> {
        self.clock = self.clock.wrapping_add(1);
        let clock = self.clock;
        let entry = self.entries.get_mut(key)?;
        entry.last_used = clock;
        self.hits += 1;
        Some(entry.slice)
    }

    /// Whether `key` still owns a slice, without touching its recency.
    pub fn contains(&self, key: &TileKey) -> bool {
        self.entries.contains_key(key)
    }

    /// The slice owned by `key`, without touching its recency.
    pub fn peek(&self, key: &TileKey) -> Option<u32> {
        self.entries.get(key).map(|entry| entry.slice)
    }

    /// Reserve a slice for `key`, evicting the least recently used tile when
    /// the pool is full. `None` means the pool holds no evictable slice.
    pub fn acquire(&mut self, key: TileKey) -> Option<Resident> {
        self.clock = self.clock.wrapping_add(1);
        let clock = self.clock;
        if let Some(entry) = self.entries.get_mut(&key) {
            entry.last_used = clock;
            self.hits += 1;
            return Some(Resident::Hit(entry.slice));
        }
        self.misses += 1;
        let slice = match self.free.pop() {
            Some(slice) => slice,
            None => {
                let (evicted_key, slice) = self
                    .entries
                    .iter()
                    .min_by_key(|(_, entry)| entry.last_used)
                    .map(|(key, entry)| (*key, entry.slice))?;
                self.entries.remove(&evicted_key);
                self.evictions += 1;
                slice
            }
        };
        self.entries.insert(
            key,
            Entry {
                slice,
                last_used: clock,
            },
        );
        Some(Resident::Upload(slice))
    }

    /// Drop every assignment, as after a device loss.
    pub fn reset(&mut self) {
        self.entries.clear();
        self.free = (0..self.capacity).rev().collect();
        self.clock = 0;
    }
}

/// One layer's indirection row: slice per `(tx, ty)`, [`BLANK_SLICE`] when the
/// tile is not resident.
pub fn indirection_map(
    tiles_x: u32,
    tiles_y: u32,
    mut slice: impl FnMut(u32, u32) -> Option<u32>,
) -> Vec<u16> {
    let mut map = vec![BLANK_SLICE; tiles_x as usize * tiles_y as usize];
    for ty in 0..tiles_y {
        for tx in 0..tiles_x {
            if let Some(slice) = slice(tx, ty)
                && let Ok(slice) = u16::try_from(slice)
            {
                map[(ty * tiles_x + tx) as usize] = slice;
            }
        }
    }
    map
}

/// Texture-array slice budget: the legacy floor and integrated GPUs get 512,
/// discrete GPUs up to 1024.
pub fn pool_capacity(feature_level_10_1: bool, dedicated_video_memory: u64) -> u32 {
    const GIB: u64 = 1 << 30;
    if feature_level_10_1 || dedicated_video_memory < GIB {
        512
    } else {
        1024
    }
}

/// Clamp a preferred pool slice count to a live device's texture-array layer limit.
pub fn pool_capacity_for_limits(max_texture_array_layers: u32, preferred: u32) -> u32 {
    preferred.clamp(1, max_texture_array_layers.max(1))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(block: u64) -> TileKey {
        TileKey {
            layer: 1,
            block,
            lod: 0,
            tx: 0,
            ty: 0,
        }
    }

    #[test]
    fn a_repeated_key_is_a_hit() {
        let mut pool = TilePool::new(4);
        assert_eq!(pool.acquire(key(1)), Some(Resident::Upload(0)));
        assert_eq!(pool.acquire(key(1)), Some(Resident::Hit(0)));
        assert_eq!(pool.len(), 1);
        assert_eq!(pool.hits(), 1);
        assert_eq!(pool.misses(), 1);
    }

    #[test]
    fn the_least_recently_used_tile_is_evicted_first() {
        let mut pool = TilePool::new(2);
        let first = pool.acquire(key(1));
        let second = pool.acquire(key(2));
        assert_eq!(first, Some(Resident::Upload(0)));
        assert_eq!(second, Some(Resident::Upload(1)));
        // Touch key 1 so key 2 is the oldest.
        assert_eq!(pool.get(&key(1)), Some(0));
        assert_eq!(pool.acquire(key(3)), Some(Resident::Upload(1)));
        assert_eq!(pool.evictions(), 1);
        assert_eq!(pool.get(&key(2)), None);
        assert_eq!(pool.get(&key(1)), Some(0));
        assert!(pool.contains(&key(1)));
        assert!(!pool.contains(&key(2)));
    }

    #[test]
    fn peeking_does_not_change_recency() {
        let mut pool = TilePool::new(2);
        assert_eq!(pool.acquire(key(1)), Some(Resident::Upload(0)));
        assert_eq!(pool.acquire(key(2)), Some(Resident::Upload(1)));
        assert_eq!(pool.peek(&key(1)), Some(0));
        assert_eq!(
            pool.acquire(key(3)),
            Some(Resident::Upload(0)),
            "key 1 stays the oldest after a peek"
        );
        assert_eq!(pool.peek(&key(1)), None);
        assert_eq!(pool.peek(&key(2)), Some(1));
    }

    #[test]
    fn a_reset_returns_every_slice() {
        let mut pool = TilePool::new(2);
        let _ = pool.acquire(key(1));
        let _ = pool.acquire(key(2));
        pool.reset();
        assert!(pool.is_empty());
        assert_eq!(pool.acquire(key(3)), Some(Resident::Upload(0)));
    }

    #[test]
    fn indirection_map_marks_blank_tiles() {
        let map = indirection_map(2, 2, |tx, ty| match (tx, ty) {
            (0, 0) => Some(7),
            (1, 1) => Some(9),
            _ => None,
        });
        assert_eq!(map, [7, BLANK_SLICE, BLANK_SLICE, 9]);
    }

    #[test]
    fn capacity_follows_the_hardware_floor() {
        assert_eq!(pool_capacity(true, 8 << 30), 512);
        assert_eq!(pool_capacity(false, 0), 512);
        assert_eq!(pool_capacity(false, 4 << 30), 1024);
    }

    #[test]
    fn capacity_clamps_to_downlevel_array_layer_limits() {
        assert_eq!(pool_capacity_for_limits(256, 1024), 256);
        assert_eq!(pool_capacity_for_limits(256, 512), 256);
        assert_eq!(pool_capacity_for_limits(2048, 512), 512);
        assert_eq!(pool_capacity_for_limits(0, 512), 1);
    }
}
