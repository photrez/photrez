//! Sparse premultiplied tiles for one live brush stroke.
//!
//! A move stamps only its new dabs into 256 px tiles seeded on first touch
//! from the canonical layer. A commit unpremultiplies the touched tiles once
//! and hands them to history as ordinary tile patches, so the stroke is never
//! re-rasterized from its first dab.

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use crate::layer::PixelLayer;
use crate::paint::raster::{
    RasterDab, RasterTip, dirty_tiles_in_dabs, mul_div_255, premul_pixel, stamp_pixel, unpremul,
};
use crate::parallel::{bounded_workers, global_pool, scoped_map};
use crate::tile::TilePatch;

/// Canonical and display tiles share this edge.
pub const STROKE_TILE: u32 = 256;
/// Below this many tiles one dispatch is not worth its bookkeeping.
const PARALLEL_TILES: usize = 4;

#[derive(Default)]
pub struct ActiveStrokeBuffer {
    width: u32,
    height: u32,
    /// Premultiplied RGBA per touched tile, seeded from the canonical layer.
    tiles: HashMap<(u32, u32), Vec<u8>>,
    /// Straight RGBA per tile, filled for preview or commit and dropped when
    /// a later dab touches the tile again.
    straight: HashMap<(u32, u32), Vec<u8>>,
    /// Tiles changed since the last preview drain.
    pending_preview: BTreeSet<(u32, u32)>,
    /// Accumulated time spent seeding tiles from the canonical layer.
    premultiply_us: u64,
    /// Accumulated time spent stamping dabs.
    raster_us: u64,
}

fn tile_extent(full: u32, origin: u32) -> u32 {
    full.saturating_sub(origin).min(STROKE_TILE)
}

impl ActiveStrokeBuffer {
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            ..Self::default()
        }
    }

    pub fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    pub fn premultiply_us(&self) -> u64 {
        self.premultiply_us
    }

    pub fn raster_us(&self) -> u64 {
        self.raster_us
    }

    pub fn dirty_tile_count(&self) -> usize {
        self.tiles.len()
    }

    fn tile_dims(&self, key: (u32, u32)) -> Option<(u32, u32, u32, u32)> {
        let x = key.0.checked_mul(STROKE_TILE)?;
        let y = key.1.checked_mul(STROKE_TILE)?;
        let w = tile_extent(self.width, x);
        let h = tile_extent(self.height, y);
        (w > 0 && h > 0).then_some((x, y, w, h))
    }

    /// Seed one tile from the canonical layer, premultiplying each pixel.
    fn seed_tile(&mut self, layer: &PixelLayer, key: (u32, u32)) {
        if self.tiles.contains_key(&key) {
            return;
        }
        if let Some(data) = seed_tile_data(layer, key, self.width, self.height) {
            self.tiles.insert(key, data);
        }
    }

    /// Stamp only the newly emitted dabs into the sparse tiles.
    pub fn stamp(
        &mut self,
        layer: &PixelLayer,
        dabs: &[RasterDab],
        brush: f64,
        eraser: bool,
        tip: &RasterTip<'_>,
    ) {
        if dabs.is_empty()
            || layer.width != self.width
            || layer.height != self.height
            || self.width == 0
            || self.height == 0
        {
            return;
        }
        let started = std::time::Instant::now();
        let mut touched = BTreeSet::new();
        for dab in dabs {
            for key in dab_tiles(dab, brush, self.width, self.height) {
                touched.insert(key);
            }
        }
        let seed_started = std::time::Instant::now();
        let missing: Vec<(u32, u32)> = touched
            .iter()
            .copied()
            .filter(|key| !self.tiles.contains_key(key))
            .collect();
        if missing.len() >= PARALLEL_TILES {
            let (width, height) = (self.width, self.height);
            let seeded = scoped_map(&missing, bounded_workers(), |key| {
                (*key, seed_tile_data(layer, *key, width, height))
            });
            for (key, data) in seeded {
                if let Some(data) = data {
                    self.tiles.insert(key, data);
                }
            }
        } else {
            for key in missing {
                self.seed_tile(layer, key);
            }
        }
        self.premultiply_us = self
            .premultiply_us
            .saturating_add(u64::try_from(seed_started.elapsed().as_micros()).unwrap_or(u64::MAX));

        let keys: Vec<(u32, u32)> = touched
            .iter()
            .copied()
            .filter(|key| self.tiles.contains_key(key))
            .collect();
        let plan = StampPlan::new(tip);
        let mut jobs: Vec<StampJob> = Vec::with_capacity(keys.len());
        for key in &keys {
            let Some((_, _, tw, th)) = self.tile_dims(*key) else {
                continue;
            };
            if let Some(tile) = self.tiles.remove(key) {
                jobs.push((*key, tile, tw, th));
            }
        }
        if jobs.len() >= PARALLEL_TILES {
            let dabs: Arc<[RasterDab]> = dabs.to_vec().into();
            let tip_data: Arc<[u8]> = tip.data.into();
            let stamped = global_pool().map(jobs, move |(key, mut tile, tw, th)| {
                let tip = plan.tip(&tip_data);
                stamp_tile(&mut tile, tw, th, key, &dabs, brush, eraser, &tip, &plan);
                (key, tile)
            });
            for (key, tile) in stamped {
                self.tiles.insert(key, tile);
            }
        } else {
            for (key, mut tile, tw, th) in jobs {
                stamp_tile(&mut tile, tw, th, key, dabs, brush, eraser, tip, &plan);
                self.tiles.insert(key, tile);
            }
        }
        for key in keys {
            self.pending_preview.insert(key);
            self.straight.remove(&key);
        }
        self.raster_us = self
            .raster_us
            .saturating_add(u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX));
    }

    /// Mark every touched tile for the next preview pass.
    pub fn mark_all_pending(&mut self) {
        for key in self.tiles.keys() {
            self.pending_preview.insert(*key);
        }
    }

    /// The stroke tiles changed since the last call.
    pub fn take_pending_tiles(&mut self) -> Vec<(u32, u32)> {
        std::mem::take(&mut self.pending_preview)
            .into_iter()
            .collect()
    }

    /// One touched tile's `(x, y, width, height)`.
    pub fn tile_rect(&self, key: (u32, u32)) -> Option<(u32, u32, u32, u32)> {
        self.tile_dims(key)
    }

    /// Every touched tile as `(x, y, width, height)`, in stable order.
    pub fn populated_tiles(&self) -> Vec<(u32, u32, u32, u32)> {
        let mut keys: Vec<(u32, u32)> = self.tiles.keys().copied().collect();
        keys.sort_unstable();
        keys.into_iter()
            .filter_map(|key| self.tile_dims(key))
            .collect()
    }

    /// One document-space region with this stroke's tiles laid over the
    /// canonical layer. Tiles outside the stroke stay canonical.
    pub fn region_rgba(
        &mut self,
        layer: &PixelLayer,
        x: u32,
        y: u32,
        w: u32,
        h: u32,
    ) -> Option<Vec<u8>> {
        if w == 0
            || h == 0
            || layer.width != self.width
            || layer.height != self.height
            || x.checked_add(w)? > self.width
            || y.checked_add(h)? > self.height
        {
            return None;
        }
        let mut keys = Vec::new();
        let tx0 = x / STROKE_TILE;
        let ty0 = y / STROKE_TILE;
        let tx1 = (x + w - 1) / STROKE_TILE;
        let ty1 = (y + h - 1) / STROKE_TILE;
        for ty in ty0..=ty1 {
            for tx in tx0..=tx1 {
                let key = (tx, ty);
                if self.tiles.contains_key(&key) {
                    keys.push(key);
                }
            }
        }
        self.fill_straight(&keys);
        let mut out = vec![0u8; w as usize * h as usize * 4];
        for ty in ty0..=ty1 {
            for tx in tx0..=tx1 {
                let key = (tx, ty);
                let Some((tile_x, tile_y, tw, th)) = self.tile_dims(key) else {
                    continue;
                };
                let ix0 = tile_x.max(x);
                let row0 = tile_y.max(y);
                let ix1 = (tile_x + tw).min(x + w);
                let row1 = (tile_y + th).min(y + h);
                if ix0 >= ix1 || row0 >= row1 {
                    continue;
                }
                let row_bytes = (ix1 - ix0) as usize * 4;
                let straight = self.straight.get(&key);
                for row in row0..row1 {
                    let dst = (((row - y) * w + (ix0 - x)) as usize) * 4;
                    match straight {
                        Some(data) => {
                            let src = (((row - tile_y) * tw + (ix0 - tile_x)) as usize) * 4;
                            out[dst..dst + row_bytes].copy_from_slice(&data[src..src + row_bytes]);
                        }
                        None => {
                            layer.read_row_into(
                                ix0,
                                row,
                                ix1 - ix0,
                                &mut out[dst..dst + row_bytes],
                            );
                        }
                    }
                }
            }
        }
        Some(out)
    }

    fn fill_straight(&mut self, keys: &[(u32, u32)]) {
        let missing: Vec<(u32, u32)> = keys
            .iter()
            .copied()
            .filter(|key| !self.straight.contains_key(key))
            .filter(|key| self.tiles.contains_key(key))
            .collect();
        if missing.len() >= PARALLEL_TILES {
            let mut jobs: Vec<((u32, u32), Vec<u8>)> = Vec::with_capacity(missing.len());
            for key in missing {
                if let Some(tile) = self.tiles.remove(&key) {
                    jobs.push((key, tile));
                }
            }
            let converted = global_pool().map(jobs, |(key, tile)| {
                let straight = unpremul_tile(&tile);
                (key, tile, straight)
            });
            for (key, tile, straight) in converted {
                self.tiles.insert(key, tile);
                self.straight.insert(key, straight);
            }
        } else {
            for key in missing {
                let data = unpremul_tile(&self.tiles[&key]);
                self.straight.insert(key, data);
            }
        }
    }

    /// Close the stroke: cover exactly the rasterizer's dirty tile bbox and
    /// return straight-alpha patches plus the unpremultiply time.
    pub fn into_patches(
        mut self,
        layer: &PixelLayer,
        all_dabs: &[RasterDab],
        brush: f64,
        eraser: bool,
        tip: &RasterTip<'_>,
    ) -> (Vec<TilePatch>, u64) {
        if layer.width != self.width || layer.height != self.height {
            return (Vec::new(), 0);
        }
        let plan = StampPlan::new(tip);
        for tref in dirty_tiles_in_dabs(self.width as usize, self.height as usize, brush, all_dabs)
        {
            let key = (
                (tref.x / STROKE_TILE as i64) as u32,
                (tref.y / STROKE_TILE as i64) as u32,
            );
            if self.tiles.contains_key(&key) {
                continue;
            }
            self.seed_tile(layer, key);
            let Some((_, _, tw, th)) = self.tile_dims(key) else {
                continue;
            };
            if let Some(tile) = self.tiles.get_mut(&key) {
                stamp_tile(tile, tw, th, key, all_dabs, brush, eraser, tip, &plan);
            }
        }
        let mut keys: Vec<(u32, u32)> = self.tiles.keys().copied().collect();
        keys.sort_unstable();
        let started = std::time::Instant::now();
        self.fill_straight(&keys);
        let patch_us = u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX);
        let mut patches = Vec::with_capacity(keys.len());
        for key in keys {
            let Some((x, y, w, h)) = self.tile_dims(key) else {
                continue;
            };
            let Some(data) = self.straight.remove(&key) else {
                continue;
            };
            patches.push(TilePatch {
                x: x as i64,
                y: y as i64,
                w: w as usize,
                h: h as usize,
                data,
            });
        }
        (patches, patch_us)
    }
}

fn unpremul_tile(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len());
    for i in (0..data.len()).step_by(4) {
        out.extend_from_slice(&unpremul(data, i));
    }
    out
}

/// One sparse tile's premultiplied bytes, read from the canonical layer.
/// The stroke tile edge equals `TILE`, so the key names the canonical tile.
fn seed_tile_data(layer: &PixelLayer, key: (u32, u32), width: u32, height: u32) -> Option<Vec<u8>> {
    let x = key.0.checked_mul(STROKE_TILE)?;
    let y = key.1.checked_mul(STROKE_TILE)?;
    let w = tile_extent(width, x);
    let h = tile_extent(height, y);
    if w == 0 || h == 0 || layer.width != width || layer.height != height {
        return None;
    }
    let row_bytes = w as usize * 4;
    let mut data = vec![0u8; row_bytes * h as usize];
    let Some(tile) = layer.tile(key.0, key.1) else {
        return Some(data);
    };
    for row in 0..h as usize {
        let source = tile[row * row_bytes..][..row_bytes].as_chunks::<4>().0;
        let target = data[row * row_bytes..][..row_bytes].as_chunks_mut::<4>().0;
        for (dst, src) in target.iter_mut().zip(source) {
            *dst = premul_pixel(src);
        }
    }
    Some(data)
}

/// Tile keys one dab can stamp, using the rasterizer's own clamped stamp box.
fn dab_tiles(dab: &RasterDab, brush: f64, width: u32, height: u32) -> Vec<(u32, u32)> {
    let r = brush / 2.0;
    let fx = dab.x - r;
    let fy = dab.y - r;
    let ox = fx.round() as i64;
    let oy = fy.round() as i64;
    let px0 = ox.clamp(0, width as i64);
    let py0 = oy.clamp(0, height as i64);
    let px1 = (ox + brush as i64).clamp(0, width as i64);
    let py1 = (oy + brush as i64).clamp(0, height as i64);
    let mut out = Vec::new();
    if px0 >= px1 || py0 >= py1 {
        return out;
    }
    let tile = STROKE_TILE as i64;
    for ty in (py0 / tile)..=((py1 - 1) / tile) {
        for tx in (px0 / tile)..=((px1 - 1) / tile) {
            out.push((tx as u32, ty as u32));
        }
    }
    out
}

/// What one tip contributes that is the same for every dab and tile: its
/// dimensions and, when every texel shares one RGB, that colour. The app's
/// tips are an alpha mask over one colour, so the constant case is the hot one.
#[derive(Clone)]
struct StampPlan {
    width: usize,
    height: usize,
    color: Option<[u8; 3]>,
    /// Premultiplied source per channel and 8-bit stamp alpha, so the blend
    /// loop does not divide for the source term on every pixel.
    source: [[u32; 256]; 3],
}

impl StampPlan {
    fn new(tip: &RasterTip<'_>) -> Self {
        let color = tip
            .data
            .as_chunks::<4>()
            .0
            .split_first()
            .and_then(|(first, rest)| {
                let rgb = [first[0], first[1], first[2]];
                rest.iter()
                    .all(|px| px[0] == rgb[0] && px[1] == rgb[1] && px[2] == rgb[2])
                    .then_some(rgb)
            });
        let mut source = [[0u32; 256]; 3];
        if let Some(rgb) = color {
            for (channel, table) in source.iter_mut().enumerate() {
                for (alpha, slot) in table.iter_mut().enumerate() {
                    *slot = mul_div_255(rgb[channel] as u32, alpha as u32);
                }
            }
        }
        Self {
            width: tip.width,
            height: tip.height,
            color,
            source,
        }
    }

    fn tip<'a>(&self, data: &'a [u8]) -> RasterTip<'a> {
        RasterTip {
            width: self.width,
            height: self.height,
            data,
        }
    }
}

/// The non-zero mask span of one tip row, as offsets into a `tip_xs` list.
fn mask_span(tip_xs: &[u32], mask_row: &[u8]) -> Option<(usize, usize)> {
    let start = tip_xs
        .iter()
        .position(|tx| mask_row[*tx as usize * 4 + 3] != 0)?;
    let end = tip_xs
        .iter()
        .rposition(|tx| mask_row[*tx as usize * 4 + 3] != 0)
        .map(|index| index + 1)
        .unwrap_or(start);
    Some((start, end))
}

/// One stamp dispatch: tile key, tile buffer, and the tile's width/height.
type StampJob = ((u32, u32), Vec<u8>, u32, u32);

#[allow(clippy::too_many_arguments)] // tile identity plus the stamp record
fn stamp_tile(
    tile: &mut [u8],
    tw: u32,
    th: u32,
    key: (u32, u32),
    dabs: &[RasterDab],
    brush: f64,
    eraser: bool,
    tip: &RasterTip<'_>,
    plan: &StampPlan,
) {
    let tile_x = key.0 * STROKE_TILE;
    let tile_y = key.1 * STROKE_TILE;
    let r = brush / 2.0;
    let iw = tip.width;
    let ih = tip.height;
    let stamp = brush.max(f64::MIN_POSITIVE);
    let mut tip_xs: Vec<u32> = Vec::new();
    for dab in dabs {
        let fx = dab.x - r;
        let fy = dab.y - r;
        let ox = fx.round() as i64;
        let oy = fy.round() as i64;
        let px0 = ox.clamp(0, tw as i64 + tile_x as i64);
        let py0 = oy.clamp(0, th as i64 + tile_y as i64);
        let px1 = (ox + brush as i64).clamp(0, tw as i64 + tile_x as i64);
        let py1 = (oy + brush as i64).clamp(0, th as i64 + tile_y as i64);
        let ix0 = px0.max(tile_x as i64);
        let ix1 = px1.min(tile_x as i64 + tw as i64);
        let row0 = py0.max(tile_y as i64);
        let row1 = py1.min(tile_y as i64 + th as i64);
        if ix0 >= ix1 || row0 >= row1 {
            continue;
        }
        let dab_alpha = (dab.alpha.clamp(0.0, 1.0) * 255.0).round() as u32;
        if dab_alpha == 0 {
            continue;
        }
        tip_xs.clear();
        tip_xs.extend((ix0..ix1).map(|px| {
            ((px as f64 + 0.5 - fx) * iw as f64 / stamp)
                .floor()
                .clamp(0.0, iw.saturating_sub(1) as f64) as u32
        }));
        let column_base = (ix0 - tile_x as i64) as usize;
        let color = plan.color;
        for py in row0..row1 {
            let tip_y = ((py as f64 + 0.5 - fy) * ih as f64 / stamp)
                .floor()
                .clamp(0.0, ih.saturating_sub(1) as f64) as usize;
            let mask_row = &tip.data[tip_y * iw * 4..][..iw * 4];
            let local_row = (py - tile_y as i64) as usize * tw as usize;
            let row = &mut tile[local_row * 4..][..tw as usize * 4];
            match color {
                Some(color) => {
                    let Some((start, end)) = mask_span(&tip_xs, mask_row) else {
                        continue;
                    };
                    let span = &mut row[(column_base + start) * 4..(column_base + end) * 4];
                    if eraser {
                        for (dst, &tx) in span
                            .as_chunks_mut::<4>()
                            .0
                            .iter_mut()
                            .zip(&tip_xs[start..end])
                        {
                            let sa = mul_div_255(mask_row[tx as usize * 4 + 3] as u32, dab_alpha);
                            if sa == 0 {
                                continue;
                            }
                            if sa == 255 {
                                dst.fill(0);
                                continue;
                            }
                            let inv = 255 - sa;
                            for slot in dst.iter_mut() {
                                *slot = mul_div_255(*slot as u32, inv) as u8;
                            }
                        }
                    } else {
                        let source = &plan.source;
                        for (dst, &tx) in span
                            .as_chunks_mut::<4>()
                            .0
                            .iter_mut()
                            .zip(&tip_xs[start..end])
                        {
                            let sa = mul_div_255(mask_row[tx as usize * 4 + 3] as u32, dab_alpha);
                            if sa == 0 {
                                continue;
                            }
                            if sa == 255 {
                                dst[0] = color[0];
                                dst[1] = color[1];
                                dst[2] = color[2];
                                dst[3] = 255;
                                continue;
                            }
                            let inv = 255 - sa;
                            let alpha = sa as usize;
                            dst[0] =
                                (source[0][alpha] + mul_div_255(dst[0] as u32, inv)).min(255) as u8;
                            dst[1] =
                                (source[1][alpha] + mul_div_255(dst[1] as u32, inv)).min(255) as u8;
                            dst[2] =
                                (source[2][alpha] + mul_div_255(dst[2] as u32, inv)).min(255) as u8;
                            dst[3] = (sa + mul_div_255(dst[3] as u32, inv)).min(255) as u8;
                        }
                    }
                }
                None => {
                    for px in ix0..ix1 {
                        let ti = (tip_y * iw + tip_xs[(px - ix0) as usize] as usize) * 4;
                        let sa = mul_div_255(tip.data[ti + 3] as u32, dab_alpha);
                        let di = (local_row + (px - tile_x as i64) as usize) * 4;
                        let dst = &mut tile[di..di + 4];
                        stamp_pixel(dst, &tip.data[ti..ti + 4], sa, eraser);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paint::raster::raster_shadow;

    fn test_tip() -> Vec<u8> {
        let edge = 7usize;
        let mut data = Vec::with_capacity(edge * edge * 4);
        for y in 0..edge {
            for x in 0..edge {
                let dx = x as f64 - 3.0;
                let dy = y as f64 - 3.0;
                let alpha = (255.0 * (1.0 - (dx * dx + dy * dy).sqrt() / 4.0).clamp(0.0, 1.0))
                    .round() as u8;
                data.extend_from_slice(&[200, 100, 50, alpha]);
            }
        }
        data
    }

    /// A base with semi-transparent pixels, so the premultiply round trip is
    /// visibly lossy where a dab never lands.
    fn base_layer(width: u32, height: u32) -> PixelLayer {
        let mut pixels = Vec::with_capacity(width as usize * height as usize * 4);
        for y in 0..height {
            for x in 0..width {
                pixels.extend_from_slice(&[
                    (x % 251) as u8,
                    (y % 241) as u8,
                    ((x + y) % 233) as u8,
                    if (x + y) % 7 == 0 { 100 } else { 255 },
                ]);
            }
        }
        PixelLayer::new(width, height, pixels)
    }

    fn premultiplied_base(layer: &PixelLayer) -> Vec<u8> {
        let row_major = layer.to_row_major();
        let mut out = Vec::with_capacity(row_major.len());
        for px in row_major.as_chunks::<4>().0 {
            out.extend_from_slice(&premul_pixel(px));
        }
        out
    }

    fn dab(x: f64, y: f64, alpha: f64) -> RasterDab {
        RasterDab { x, y, alpha }
    }

    /// Stamp one dab at a time, convert a preview region mid-stroke (which
    /// fills and then invalidates the straight cache), and compare the final
    /// patches tile for tile with the batch rasterizer.
    fn assert_parity(
        layer: &PixelLayer,
        dabs: &[RasterDab],
        eraser: bool,
        brush: f64,
        tip_data: &[u8],
    ) {
        let tip = RasterTip {
            width: 7,
            height: 7,
            data: tip_data,
        };
        let (w, h) = (layer.width as usize, layer.height as usize);
        let (shadow, shadow_tiles) = raster_shadow(
            w,
            h,
            true,
            Some(premultiplied_base(layer)),
            eraser,
            brush,
            dabs,
            &tip,
        );
        let mut buffer = ActiveStrokeBuffer::new(layer.width, layer.height);
        for (index, one) in dabs.iter().enumerate() {
            buffer.stamp(layer, std::slice::from_ref(one), brush, eraser, &tip);
            let pending = buffer.take_pending_tiles();
            if index == dabs.len() / 2
                && let Some(key) = pending.first().copied()
                && let Some((x, y, tw, th)) = buffer.tile_dims(key)
            {
                assert!(buffer.region_rgba(layer, x, y, tw, th).is_some());
            }
        }
        let (patches, _) = buffer.into_patches(layer, dabs, brush, eraser, &tip);
        let mut ours: HashMap<(i64, i64), Vec<u8>> = HashMap::new();
        for patch in patches {
            assert!(ours.insert((patch.x, patch.y), patch.data).is_none());
        }
        assert_eq!(ours.len(), shadow_tiles.len(), "same dirty tile set");
        for tile in shadow_tiles {
            let data = ours
                .get(&(tile.x, tile.y))
                .unwrap_or_else(|| panic!("missing tile {},{}", tile.x, tile.y));
            assert_eq!(
                data, &tile.data,
                "tile {},{} differs from the batch rasterizer (digest {})",
                tile.x, tile.y, shadow.digest
            );
        }
    }

    #[test]
    fn incremental_commit_matches_the_batch_rasterizer() {
        let tip_data = test_tip();
        let layer = base_layer(600, 400);
        assert_parity(&layer, &[dab(30.4, 30.7, 1.0)], false, 24.0, &tip_data);
        assert_parity(&layer, &[dab(250.2, 120.9, 0.35)], false, 40.0, &tip_data);
        assert_parity(
            &layer,
            &[
                dab(200.0, 200.0, 0.5),
                dab(230.0, 210.0, 0.5),
                dab(260.0, 220.0, 0.5),
                dab(290.0, 230.0, 0.5),
            ],
            false,
            90.0,
            &tip_data,
        );
        assert_parity(
            &layer,
            &[dab(300.0, 180.0, 1.0), dab(340.0, 200.0, 0.7)],
            true,
            120.0,
            &tip_data,
        );
        // More than four tiles forces the parallel stamp path.
        assert_parity(&layer, &[dab(300.0, 200.0, 0.8)], false, 330.0, &tip_data);
        assert_parity(&layer, &[dab(590.0, 390.0, 0.9)], false, 64.0, &tip_data);
    }

    /// A tip whose RGB varies per texel keeps the general per-pixel colour
    /// path; it must produce the same bytes as the batch rasterizer too.
    #[test]
    fn incremental_commit_matches_the_batch_rasterizer_for_a_varied_tip() {
        let edge = 7usize;
        let mut tip_data = Vec::with_capacity(edge * edge * 4);
        for y in 0..edge {
            for x in 0..edge {
                let dx = x as f64 - 3.0;
                let dy = y as f64 - 3.0;
                let alpha = (255.0 * (1.0 - (dx * dx + dy * dy).sqrt() / 4.0).clamp(0.0, 1.0))
                    .round() as u8;
                tip_data.extend_from_slice(&[
                    (x * 31) as u8,
                    (y * 47) as u8,
                    ((x + y) * 17) as u8,
                    alpha,
                ]);
            }
        }
        let layer = base_layer(600, 400);
        assert_parity(&layer, &[dab(300.0, 180.0, 0.9)], false, 120.0, &tip_data);
        assert_parity(&layer, &[dab(300.0, 180.0, 0.9)], true, 90.0, &tip_data);
    }

    #[test]
    fn undabbed_semi_transparent_pixels_keep_the_premultiply_round_trip() {
        let tip_data = test_tip();
        let layer = base_layer(600, 400);
        let tip = RasterTip {
            width: 7,
            height: 7,
            data: &tip_data,
        };
        // Find a pixel in tile 0,0 that the dab cannot cover and whose
        // premultiply round trip is lossy.
        let base = premultiplied_base(&layer);
        let mut lossy = None;
        'search: for py in 0..100u32 {
            for px in 0..100u32 {
                let i = ((py * layer.width + px) as usize) * 4;
                let original = layer.pixel_at(px, py);
                let expected = unpremul(&base, i);
                if original != expected {
                    lossy = Some((px, py, original.to_vec(), expected));
                    break 'search;
                }
            }
        }
        let (px, py, original, expected) = lossy.expect("a lossy semi-transparent fixture pixel");
        assert_ne!(original, expected.to_vec());
        // The dab lands in the same dirty tile but does not cover the pixel.
        let dabs = [dab(200.0, 20.0, 1.0)];
        let mut buffer = ActiveStrokeBuffer::new(layer.width, layer.height);
        buffer.stamp(&layer, &dabs, 16.0, false, &tip);
        let (patches, _) = buffer.into_patches(&layer, &dabs, 16.0, false, &tip);
        let tile = patches
            .iter()
            .find(|patch| patch.x == 0 && patch.y == 0)
            .expect("the dab keeps tile 0,0 dirty");
        let at = ((py as usize * 256) + px as usize) * 4;
        assert_eq!(&tile.data[at..at + 4], &expected);
    }

    #[test]
    fn premul_pixel_uses_round_half_for_255_and_preserves_untouched_tile_pixel() {
        assert_eq!(premul_pixel(&[126, 126, 126, 10]), [5, 5, 5, 10]);
        let mut pixels = vec![0u8; 256 * 256 * 4];
        pixels[0..4].copy_from_slice(&[126, 126, 126, 10]);
        let layer = PixelLayer::new(256, 256, pixels);
        let tip_data = test_tip();
        let tip = RasterTip {
            width: 7,
            height: 7,
            data: &tip_data,
        };
        let dabs = [dab(200.0, 200.0, 1.0)];
        let mut buffer = ActiveStrokeBuffer::new(256, 256);
        buffer.stamp(&layer, &dabs, 16.0, false, &tip);
        let (patches, _) = buffer.into_patches(&layer, &dabs, 16.0, false, &tip);
        let tile = patches
            .iter()
            .find(|patch| patch.x == 0 && patch.y == 0)
            .expect("tile 0,0");
        assert_eq!(&tile.data[0..4], &[128, 128, 128, 10]);
    }

    /// Phase breakdown for the 800 px stroke shape the input baseline uses:
    /// a 4096x1024 layer, 40 moves across the usable width, one dab per move.
    /// Ignored so normal `cargo test` is unaffected; run with:
    ///   cargo test -p photrez-raster --lib stroke_buffer_bench_phases -- --ignored --nocapture
    #[test]
    #[ignore = "timing probe: run explicitly when changing the stroke kernels"]
    fn stroke_buffer_bench_phases() {
        let layer = base_layer(4096, 1024);
        let tip_data = test_tip();
        let tip = RasterTip {
            width: 7,
            height: 7,
            data: &tip_data,
        };
        let brush = 800.0f64;
        let margin = 401.0f64;
        let usable = 4096.0 - margin * 2.0;
        let moves = 40usize;
        let dabs: Vec<RasterDab> = (0..moves)
            .map(|step| {
                let fraction = (step + 1) as f64 / moves as f64;
                dab(margin + usable * fraction, margin, 0.8)
            })
            .collect();
        // Warm the allocator and the page cache once.
        let mut warm = ActiveStrokeBuffer::new(layer.width, layer.height);
        warm.stamp(&layer, &dabs[..1], brush, false, &tip);
        let _ = warm.into_patches(&layer, &dabs[..1], brush, false, &tip);

        let mut buffer = ActiveStrokeBuffer::new(layer.width, layer.height);
        for one in &dabs {
            buffer.stamp(&layer, std::slice::from_ref(one), brush, false, &tip);
            let _ = buffer.take_pending_tiles();
        }
        let premultiply_us = buffer.premultiply_us();
        let raster_us = buffer.raster_us();
        let (patches, patch_us) = buffer.into_patches(&layer, &dabs, brush, false, &tip);
        println!(
            "stroke probe (4096x1024, brush 800, {moves} moves): premultiply_us {premultiply_us}, \
             raster_us {raster_us}, patch_us {patch_us}, patches {}",
            patches.len()
        );
        // What part of raster_us is thread spawn? One scope per move with the
        // 16 tiles an 800 px dab can touch, each thread doing nothing.
        let spawn_started = std::time::Instant::now();
        for _ in 0..moves {
            std::thread::scope(|scope| {
                for _ in 0..16 {
                    scope.spawn(|| {});
                }
            });
        }
        println!(
            "spawn-only probe ({} scopes x 16 empty threads): {} us",
            moves,
            spawn_started.elapsed().as_micros()
        );
        // The pool's bookkeeping alone for the same 640 tile jobs.
        let pool = global_pool();
        let dispatch_started = std::time::Instant::now();
        let done = pool.map((0..moves * 16).collect(), |_| ());
        println!(
            "pool dispatch probe ({} empty jobs): {} us ({} done)",
            moves * 16,
            dispatch_started.elapsed().as_micros(),
            done.len()
        );
        // Column mapping is one float chain per dab column, per tile.
        let map_started = std::time::Instant::now();
        let mut sink = 0u64;
        for one in &dabs {
            for tile in 0..16u32 {
                let left = (one.x - 400.0).max(tile as f64 * 256.0);
                for px in 0..256u32 {
                    sink = sink.wrapping_add(
                        ((left + px as f64 + 0.5 - (one.x - 400.0)) * 7.0 / 800.0)
                            .floor()
                            .clamp(0.0, 6.0) as u64,
                    );
                }
            }
        }
        println!(
            "tip column mapping probe ({} dabs x 16 tiles x 256 columns): {} us (sink {sink})",
            dabs.len(),
            map_started.elapsed().as_micros()
        );
    }

    #[test]
    fn populated_tiles_reports_every_touched_tile_with_its_extent() {
        let tip_data = test_tip();
        let tip = RasterTip {
            width: 7,
            height: 7,
            data: &tip_data,
        };
        let layer = base_layer(300, 100);
        let mut buffer = ActiveStrokeBuffer::new(layer.width, layer.height);
        buffer.stamp(&layer, &[dab(20.0, 20.0, 1.0)], 24.0, false, &tip);
        buffer.stamp(&layer, &[dab(280.0, 20.0, 1.0)], 24.0, false, &tip);
        assert_eq!(
            buffer.populated_tiles(),
            vec![(0, 0, 256, 100), (256, 0, 44, 100)]
        );
    }

    #[test]
    fn mark_all_pending_replays_every_touched_tile() {
        let tip_data = test_tip();
        let tip = RasterTip {
            width: 7,
            height: 7,
            data: &tip_data,
        };
        let layer = base_layer(300, 100);
        let mut buffer = ActiveStrokeBuffer::new(layer.width, layer.height);
        buffer.stamp(&layer, &[dab(20.0, 20.0, 1.0)], 24.0, false, &tip);
        buffer.stamp(&layer, &[dab(280.0, 20.0, 1.0)], 24.0, false, &tip);
        let _ = buffer.take_pending_tiles();
        assert!(buffer.take_pending_tiles().is_empty());
        buffer.mark_all_pending();
        assert_eq!(
            buffer.take_pending_tiles(),
            vec![(0, 0), (1, 0)],
            "every touched tile replays after a refused preview"
        );
    }

    #[test]
    fn preview_region_reads_canonical_outside_the_stroke() {
        let tip_data = test_tip();
        let layer = base_layer(600, 400);
        let tip = RasterTip {
            width: 7,
            height: 7,
            data: &tip_data,
        };
        let mut buffer = ActiveStrokeBuffer::new(layer.width, layer.height);
        let dabs = [dab(300.0, 200.0, 1.0)];
        buffer.stamp(&layer, &dabs, 24.0, false, &tip);
        let key = buffer
            .take_pending_tiles()
            .first()
            .copied()
            .expect("a tile");
        let (x, y, w, h) = buffer.tile_dims(key).expect("tile dimensions");
        let region = buffer.region_rgba(&layer, x, y, w, h).expect("region");
        assert_eq!(region.len(), w as usize * h as usize * 4);
        // The far corner of the region is outside the stamp: canonical bytes.
        let canonical = layer.snapshot_region(x as i64, y as i64, w as usize, h as usize);
        let corner = ((h as usize - 1) * w as usize + (w as usize - 1)) * 4;
        assert_eq!(&region[corner..corner + 4], &canonical[corner..corner + 4]);
    }
    fn crop_rect(
        w: usize,
        h: usize,
        brush: f64,
        dabs: &[RasterDab],
    ) -> (usize, usize, usize, usize) {
        let margin = (brush / 2.0).ceil() as i64 + 2;
        let (mut min_x, mut min_y, mut max_x, mut max_y) = (
            f64::INFINITY,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::NEG_INFINITY,
        );
        for dab in dabs {
            min_x = min_x.min(dab.x);
            min_y = min_y.min(dab.y);
            max_x = max_x.max(dab.x);
            max_y = max_y.max(dab.y);
        }
        let x0 = ((min_x.floor() as i64) - margin).clamp(0, w as i64 - 1);
        let y0 = ((min_y.floor() as i64) - margin).clamp(0, h as i64 - 1);
        let x1 = ((max_x.ceil() as i64) + margin).clamp(x0 + 1, w as i64);
        let y1 = ((max_y.ceil() as i64) + margin).clamp(y0 + 1, h as i64);
        let crop_x = (x0 / 256) * 256;
        let crop_y = (y0 / 256) * 256;
        let crop_right = (((x1 - 1) / 256 + 1) * 256).min(w as i64);
        let crop_bottom = (((y1 - 1) / 256 + 1) * 256).min(h as i64);
        (
            crop_x as usize,
            crop_y as usize,
            (crop_right - crop_x) as usize,
            (crop_bottom - crop_y) as usize,
        )
    }

    /// The pre-incremental commit rasterized a tile-aligned crop with dabs
    /// shifted into crop space. The sparse buffer uses absolute coordinates;
    /// this proves the two produce the same bytes, not just the same pixels.
    #[test]
    fn incremental_commit_matches_the_crop_shifted_kernel() {
        use crate::paint::raster::rasterize_dabs;
        let layer = base_layer(600, 400);
        let tip_data = test_tip();
        let tip = RasterTip {
            width: 7,
            height: 7,
            data: &tip_data,
        };
        let cases: [(f64, Vec<RasterDab>); 4] = [
            (40.0, vec![dab(250.3, 120.7, 0.6)]),
            (
                90.0,
                vec![
                    dab(200.4, 200.2, 0.5),
                    dab(233.1, 211.9, 0.5),
                    dab(265.8, 224.4, 0.5),
                ],
            ),
            (330.0, vec![dab(310.5, 205.5, 0.8)]),
            (64.0, vec![dab(590.4, 390.6, 0.9)]),
        ];
        for (brush, dabs) in cases {
            let (w, h) = (layer.width as usize, layer.height as usize);
            let (cx, cy, cw, ch) = crop_rect(w, h, brush, &dabs);
            let mut crop_base = Vec::with_capacity(cw * ch * 4);
            for row in cy..cy + ch {
                let row_bytes = layer.snapshot_region(cx as i64, row as i64, cw, 1);
                for col in 0..cw {
                    let i = col * 4;
                    crop_base.extend_from_slice(&premul_pixel(&row_bytes[i..i + 4]));
                }
            }
            let shifted: Vec<RasterDab> = dabs
                .iter()
                .map(|dab| RasterDab {
                    x: dab.x - cx as f64,
                    y: dab.y - cy as f64,
                    alpha: dab.alpha,
                })
                .collect();
            let (_, old) = rasterize_dabs(cw, ch, crop_base, false, brush, &shifted, &tip);
            let mut old_tiles: HashMap<(i64, i64), Vec<u8>> = HashMap::new();
            for patch in old {
                old_tiles.insert((patch.x + cx as i64, patch.y + cy as i64), patch.data);
            }
            let mut buffer = ActiveStrokeBuffer::new(layer.width, layer.height);
            for one in &dabs {
                buffer.stamp(&layer, std::slice::from_ref(one), brush, false, &tip);
            }
            let (new, _) = buffer.into_patches(&layer, &dabs, brush, false, &tip);
            let mut new_tiles: HashMap<(i64, i64), Vec<u8>> = HashMap::new();
            for patch in new {
                new_tiles.insert((patch.x, patch.y), patch.data);
            }
            assert_eq!(new_tiles.len(), old_tiles.len(), "brush {brush}");
            for (key, old_data) in old_tiles {
                let new_data = new_tiles
                    .get(&key)
                    .unwrap_or_else(|| panic!("missing tile {key:?} for brush {brush}"));
                assert_eq!(
                    new_data, &old_data,
                    "tile {key:?} differs for brush {brush}"
                );
            }
        }
    }
}
