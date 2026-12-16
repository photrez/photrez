//! Level-of-detail selection for the tile pool.
//!
//! The canonical grid keeps its tile coordinates at every mip level: a tile at
//! LOD `l` covers `256 >> l` pixels of the mip. The pool therefore keys slices
//! by the same `(tx, ty)` grid and stores the chosen mip's bytes.

/// Deepest display mip the tile grid builds.
pub const MAX_LOD: u32 = 3;

/// The mip level to display at `scale` (device pixels per document pixel).
///
/// `>= 100%` zoom shows LOD 0; every halving below that steps one level down,
/// so an 8K document fitted into a window lands on LOD 3 and needs only
/// `4x4` tiles per layer.
pub fn select_lod(scale: f32) -> u32 {
    if !scale.is_finite() || scale <= 0.0 {
        return MAX_LOD;
    }
    let mut lod = 0;
    let mut threshold = 0.5_f32;
    while lod < MAX_LOD && scale <= threshold {
        lod += 1;
        threshold *= 0.5;
    }
    lod
}

/// The preload level: the coarsest mip, so a first pan or zoom frame has bytes.
pub const PRELOAD_LOD: u32 = MAX_LOD;

/// Mip pixel span of one tile at `lod`.
pub fn tile_span(lod: u32) -> u32 {
    256 >> lod.min(MAX_LOD)
}

/// Clipped dimension at `lod`, matching the grid's `div_ceil` mip rule.
pub fn mip_dim(value: u32, lod: u32) -> u32 {
    value.div_ceil(1 << lod.min(MAX_LOD))
}

/// The tile-grid extent at `lod` (the grid keeps LOD 0 tile coordinates).
pub fn tile_count(value: u32) -> u32 {
    value.div_ceil(256)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lod_zero_at_or_above_one_to_one() {
        assert_eq!(select_lod(1.0), 0);
        assert_eq!(select_lod(2.5), 0);
    }

    #[test]
    fn each_halving_steps_one_level_and_stops_at_the_deepest_mip() {
        assert_eq!(select_lod(0.99), 0);
        assert_eq!(select_lod(0.5), 1);
        assert_eq!(select_lod(0.49), 1);
        assert_eq!(select_lod(0.25), 2);
        assert_eq!(select_lod(0.2), 2);
        assert_eq!(select_lod(0.125), 3);
        assert_eq!(select_lod(0.05), 3);
    }

    #[test]
    fn invalid_scales_fall_back_to_the_deepest_mip() {
        assert_eq!(select_lod(f32::NAN), MAX_LOD);
        assert_eq!(select_lod(0.0), MAX_LOD);
        assert_eq!(select_lod(-1.0), MAX_LOD);
    }

    #[test]
    fn eight_k_fit_needs_sixteen_tiles_per_layer() {
        let scale = 800.0 / 8192.0;
        let lod = select_lod(scale);
        assert_eq!(lod, 3);
        assert_eq!(tile_count(8192), 32);
        assert_eq!(tile_span(lod), 32);
        // At LOD 3 a pool slice covers 256 mip pixels, so the 1024-pixel mip
        // needs 4x4 slices.
        assert_eq!(mip_dim(8192, lod), 1024);
        assert_eq!(mip_dim(8192, lod).div_ceil(256), 4);
        assert_eq!(mip_dim(8192, lod).div_ceil(256).pow(2), 16);
    }

    #[test]
    fn mip_dimensions_match_the_grid_rounding() {
        assert_eq!(mip_dim(256, 1), 128);
        assert_eq!(mip_dim(300, 1), 150);
        assert_eq!(mip_dim(300, 3), 38);
        assert_eq!(mip_dim(1, 3), 1);
    }
}
