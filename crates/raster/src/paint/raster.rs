//! Brush rasterizer for the live paint path and the byte-for-byte paint checks.
//! It owns no document state: callers keep the pixel store.
//!
//! Digest pipeline contract, pinned exactly:
//!   key = "tx,ty"; combined = sorted("key:fnv1a(bytes);"...) ; digest = fnv1a(utf8(combined))

use crate::tile::TilePatch;

/// FNV-1a (32-bit) - must match the recorded digest bit-for-bit.
#[cfg(any(test, feature = "test-reference"))]
pub fn fnv1a(bytes: &[u8]) -> u32 {
    let mut h: u32 = 0x811c_9dc5;
    for &b in bytes {
        h ^= b as u32;
        h = h.wrapping_mul(0x0100_0193);
    }
    h
}

pub(crate) fn mul_div_255(c: u32, a: u32) -> u32 {
    (c * a + 127) / 255
}

/// Composite one tip sample over one premultiplied destination pixel. The
/// opaque and erased-to-zero cases take the exact shortcut the general
/// fixed-point formula would produce, so both paths stay byte-identical.
#[inline]
pub(crate) fn stamp_pixel(dst: &mut [u8], tip_color: &[u8], sa: u32, eraser: bool) {
    if eraser {
        if sa == 0 {
            return;
        }
        if sa == 255 {
            dst.fill(0);
            return;
        }
        let inv = 255 - sa;
        for slot in dst.iter_mut() {
            *slot = mul_div_255(*slot as u32, inv) as u8;
        }
        return;
    }
    if sa == 0 {
        return;
    }
    if sa == 255 {
        dst[0] = tip_color[0];
        dst[1] = tip_color[1];
        dst[2] = tip_color[2];
        dst[3] = 255;
        return;
    }
    let inv = 255 - sa;
    for ch in 0..3usize {
        let sc = mul_div_255(tip_color[ch] as u32, sa);
        let dc = dst[ch] as u32;
        dst[ch] = (sc + mul_div_255(dc, inv)).min(255) as u8;
    }
    dst[3] = (sa + mul_div_255(dst[3] as u32, inv)).min(255) as u8;
}

pub(crate) fn premul_pixel(px: &[u8]) -> [u8; 4] {
    let a = px[3] as u32;
    if a == 255 {
        return [px[0], px[1], px[2], 255];
    }
    if a == 0 {
        return [0, 0, 0, 0];
    }
    let half = a / 2;
    [
        ((px[0] as u32 * a + half) / 255) as u8,
        ((px[1] as u32 * a + half) / 255) as u8,
        ((px[2] as u32 * a + half) / 255) as u8,
        px[3],
    ]
}

#[derive(Clone, Copy, Debug)]
pub struct RasterDab {
    pub x: f64,
    pub y: f64,
    pub alpha: f64,
}

/// Straight (non-premultiplied) RGBA tip bitmap - produced by the brush-tip cache.
pub struct RasterTip<'a> {
    pub width: usize,
    pub height: usize,
    pub data: &'a [u8],
}

/// Time the raster phase and the tile-extraction phase spent on one dab batch.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct RasterTimings {
    pub raster_us: u128,
    pub patchgen_us: u128,
}

#[cfg(any(test, feature = "test-reference"))]
#[derive(Debug, Clone)]
pub struct TilePatchOut {
    pub key: String,
    pub x: i64,
    pub y: i64,
    pub w: usize,
    pub h: usize,

    pub data: Vec<u8>,
}

#[cfg(any(test, feature = "test-reference"))]
#[derive(Debug)]
pub struct ShadowMeta {
    pub digest: String,
    pub tile_count: usize,
    pub changed_bytes: usize,
    pub prep_us: u128,
    pub raster_us: u128,
    pub patchgen_us: u128,
    /// Sorted-by-key "(key:hash)" pairs, so a caller can diff tile changes
    /// without shipping bytes.
    pub tile_hashes: Vec<(String, String)>,
}

const TILE: i64 = 256;

pub struct TileRef {
    pub x: i64,
    pub y: i64,
    pub w: usize,
    pub h: usize,
    pub key: String,
}

pub fn tiles_in_rect(x0: i64, y0: i64, x1: i64, y1: i64, w: i64, h: i64) -> Vec<TileRef> {
    // Contract: cx0..cx1 inclusive, edge tiles clamped.
    let cx0 = 0i64.max(x0.div_euclid(TILE));
    let cy0 = 0i64.max(y0.div_euclid(TILE));
    let max_tx = (((w as f64) / TILE as f64).ceil() as i64 - 1).max(0);
    let max_ty = (((h as f64) / TILE as f64).ceil() as i64 - 1).max(0);
    let cx1 = max_tx.min((x1 - 1).div_euclid(TILE));
    let cy1 = max_ty.min((y1 - 1).div_euclid(TILE));
    let mut out = Vec::new();
    let mut ty = cy0;
    while ty <= cy1 {
        let mut tx = cx0;
        while tx <= cx1 {
            let x = tx * TILE;
            let y = ty * TILE;
            out.push(TileRef {
                x,
                y,
                w: (TILE.min(w - x)).max(0) as usize,
                h: (TILE.min(h - y)).max(0) as usize,
                key: format!("{tx},{ty}"),
            });
            tx += 1;
        }
        ty += 1;
    }
    out
}

pub(crate) fn unpremul(buf: &[u8], i: usize) -> [u8; 4] {
    let a = buf[i + 3] as u32;
    if a == 255 {
        return [buf[i], buf[i + 1], buf[i + 2], 255];
    }
    if a == 0 {
        return [0, 0, 0, 0];
    }
    let half = a / 2;
    [
        ((buf[i] as u32 * 255 + half) / a) as u8,
        ((buf[i + 1] as u32 * 255 + half) / a) as u8,
        ((buf[i + 2] as u32 * 255 + half) / a) as u8,
        buf[i + 3],
    ]
}

/// Composite the dab batch into `buf` (premultiplied RGBA, `w * h * 4` bytes)
/// and return the raster phase in microseconds.
fn rasterize_into(
    buf: &mut [u8],
    w: usize,
    h: usize,
    eraser: bool,
    brush: f64,
    dabs: &[RasterDab],
    tip: &RasterTip,
) -> u128 {
    let started = std::time::Instant::now();
    let r = brush / 2.0;
    let iw = tip.width;
    let ih = tip.height;
    let stamp = brush.max(f64::MIN_POSITIVE);
    // One column lookup per dab, reused for every row and kept across dabs.
    let mut tip_xs: Vec<u32> = Vec::new();
    for d in dabs {
        let fx = d.x - r;
        let fy = d.y - r;
        let ox = fx.round() as i64;
        let oy = fy.round() as i64;
        let px0 = ox.clamp(0, w as i64);
        let py0 = oy.clamp(0, h as i64);
        let px1 = (ox + brush as i64).clamp(0, w as i64);
        let py1 = (oy + brush as i64).clamp(0, h as i64);
        // The stroke settings (opacity x flow) ride the dab, so the tip mask
        // stays a pure geometry/colour cache. Constant for the whole dab.
        let dab_alpha = (d.alpha.clamp(0.0, 1.0) * 255.0).round() as u32;
        // Tip data spans the full nominal diameter; map the stamp around the
        // dab centre onto it. Sampling the raw rounded offset would read only
        // the top-left corner whenever the data cap (256) is smaller than the
        // brush, and a small brush would read a transparent edge.
        tip_xs.clear();
        tip_xs.extend((px0..px1).map(|px| {
            ((px as f64 + 0.5 - fx) * iw as f64 / stamp)
                .floor()
                .clamp(0.0, iw.saturating_sub(1) as f64) as u32
        }));
        for py in py0..py1 {
            let tip_y = ((py as f64 + 0.5 - fy) * ih as f64 / stamp)
                .floor()
                .clamp(0.0, ih.saturating_sub(1) as f64) as usize;
            let row_base = tip_y * iw;
            let dst_row = py as usize * w;
            let row_start = dst_row * 4;
            let row = &mut buf[row_start..row_start + w * 4];
            for px in px0..px1 {
                let ti = (row_base + tip_xs[(px - px0) as usize] as usize) * 4;
                let sa = mul_div_255(tip.data[ti + 3] as u32, dab_alpha);
                let dst = &mut row[(px as usize) * 4..][..4];
                stamp_pixel(dst, &tip.data[ti..ti + 4], sa, eraser);
            }
        }
    }
    started.elapsed().as_micros()
}

/// Every tile the dab batch can change, using the rasterizer's own dirty
/// bbox margins. Shared with the incremental stroke buffer so its commit
/// covers exactly the tiles the batch rasterizer would emit.
pub(crate) fn dirty_tiles_in_dabs(
    w: usize,
    h: usize,
    brush: f64,
    dabs: &[RasterDab],
) -> Vec<TileRef> {
    let (mut minx, mut miny, mut maxx, mut maxy) = (
        f64::INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NEG_INFINITY,
    );
    for d in dabs {
        minx = minx.min(d.x);
        miny = miny.min(d.y);
        maxx = maxx.max(d.x);
        maxy = maxy.max(d.y);
    }
    let margin = (brush / 2.0).ceil() as i64 + 2;
    let x0 = 0i64.max((minx.floor() as i64) - margin);
    let y0 = 0i64.max((miny.floor() as i64) - margin);
    let x1 = (w as i64).min((maxx.ceil() as i64) + margin);
    let y1 = (h as i64).min((maxy.ceil() as i64) + margin);
    tiles_in_rect(x0, y0, x1, y1, w as i64, h as i64)
}

/// Visit every tile in the dab batch's dirty bbox with its unpremultiplied bytes.
fn for_each_unpremul_tile(
    buf: &[u8],
    w: usize,
    h: usize,
    brush: f64,
    dabs: &[RasterDab],
    mut visit: impl FnMut(TileRef, Vec<u8>),
) {
    for tref in dirty_tiles_in_dabs(w, h, brush, dabs) {
        let mut data = Vec::with_capacity(tref.w * tref.h * 4);
        for row in 0..tref.h as i64 {
            for col in 0..tref.w as i64 {
                let i = ((tref.y + row) * w as i64 + (tref.x + col)) as usize * 4;
                data.extend_from_slice(&unpremul(buf, i));
            }
        }
        visit(tref, data);
    }
}

/// Rasterize the dab batch onto `base` and extract its tile patches.
pub fn rasterize_dabs(
    w: usize,
    h: usize,
    base: Vec<u8>,
    eraser: bool,
    brush: f64,
    dabs: &[RasterDab],
    tip: &RasterTip,
) -> (RasterTimings, Vec<TilePatch>) {
    let mut buf = base;
    let raster_us = rasterize_into(&mut buf, w, h, eraser, brush, dabs, tip);
    let started = std::time::Instant::now();
    let mut patches = Vec::new();
    for_each_unpremul_tile(&buf, w, h, brush, dabs, |tref, data| {
        patches.push(TilePatch {
            x: tref.x,
            y: tref.y,
            w: tref.w,
            h: tref.h,
            data,
        });
    });
    let patchgen_us = started.elapsed().as_micros();
    (
        RasterTimings {
            raster_us,
            patchgen_us,
        },
        patches,
    )
}

/// Rasterize the dab batch onto a fresh buffer and extract candidate tile patches.
/// `base`: when `Some`, the raster composites the dab batch onto these EXISTING
/// pixels. When `None`, the buffer is initialized from `prep_white` (white) or
/// the blue sentinel (diagnostic shadow raster).
#[cfg(any(test, feature = "test-reference"))]
#[allow(clippy::too_many_arguments)] // flat args mirror the shadow-raster command struct
pub fn raster_shadow(
    w: usize,
    h: usize,
    prep_white: bool,
    base: Option<Vec<u8>>,
    eraser: bool,
    brush: f64,
    dabs: &[RasterDab],
    tip: &RasterTip,
) -> (ShadowMeta, Vec<TilePatchOut>) {
    let t0 = std::time::Instant::now();
    let mut buf = match base {
        Some(b) => b,
        None => {
            let mut b = vec![0u8; w * h * 4];
            for i in 0..(w * h) {
                let (r, g, bcol) = if prep_white {
                    (255u8, 255u8, 255u8)
                } else {
                    (30u8, 120u8, 220u8)
                };
                b[i * 4] = r;
                b[i * 4 + 1] = g;
                b[i * 4 + 2] = bcol;
                b[i * 4 + 3] = 255;
            }
            b
        }
    };
    let prep_us = t0.elapsed().as_micros();

    let raster_us = rasterize_into(&mut buf, w, h, eraser, brush, dabs, tip);

    let t2 = std::time::Instant::now();
    let mut tile_hashes: Vec<(String, String)> = Vec::new();
    let mut tile_patches: Vec<TilePatchOut> = Vec::new();
    let mut changed_bytes: usize = 0;
    for_each_unpremul_tile(&buf, w, h, brush, dabs, |tref, data| {
        changed_bytes += data.len();
        tile_hashes.push((tref.key.clone(), format!("{:08x}", fnv1a(&data))));
        tile_patches.push(TilePatchOut {
            key: tref.key,
            x: tref.x,
            y: tref.y,
            w: tref.w,
            h: tref.h,
            data,
        });
    });
    tile_hashes.sort_by(|a, b| a.0.cmp(&b.0));
    let combined: String = tile_hashes
        .iter()
        .map(|(k, h)| format!("{k}:{h};"))
        .collect();
    let digest = format!("{:08x}", fnv1a(combined.as_bytes()));
    let patchgen_us = t2.elapsed().as_micros();

    (
        ShadowMeta {
            digest,
            tile_count: tile_hashes.len(),
            changed_bytes,
            prep_us,
            raster_us,
            patchgen_us,
            tile_hashes,
        },
        tile_patches,
    )
}
