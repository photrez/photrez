use super::Document;
use crate::raster::tile::TilePatch;

/// Where one brush commit spent its time, plus its tile-aligned crop. Timing
/// fields are diagnostic only.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct CommitPhases {
    pub crop_x: u32,
    pub crop_y: u32,
    pub crop_w: u32,
    pub crop_h: u32,
    pub premultiply_us: u64,
    pub raster_us: u64,
    pub patch_us: u64,
    pub apply_us: u64,
}

impl Document {
    // Unified pixel history: one cursor shared with metadata history, bounded
    // by `max_depth`.

    /// Commit a brush/baked-pixel op as one `Pixel` entry: write `after`, bump
    /// epoch, and return `(after_tiles, epoch, version)`.
    pub fn apply_pixel_patch(
        &mut self,
        layer_id: &str,
        after: Vec<TilePatch>,
    ) -> Option<(Vec<TilePatch>, u64, u64)> {
        // Validate the layer exists BEFORE opening a history entry, so a failed
        // commit (missing layer) does NOT leave a phantom cursor movement.
        let epoch = self.layers.get(layer_id)?.epoch();
        // COW the change regions into the per-layer canon; the caller's
        // pre/post tile-patch args stay byte-identical to the host surface.
        let (before_arc, after_arc) = self.cow_tiles(layer_id, &after, epoch)?;
        let layer = self.layers.get_mut(layer_id)?;
        let version = self
            .history
            .apply_pixel_patch(layer_id, before_arc, after_arc);
        let epoch_after = layer.bump_epoch();
        // The GPU streams coarse mips of freshly committed tiles; build them
        // here, off the frame budget, the same way `write_region` does.
        let (mut tx0, mut ty0, mut tx1, mut ty1) = (u32::MAX, u32::MAX, 0u32, 0u32);
        for patch in &after {
            let x0 = patch.x as u32 / 256;
            let y0 = patch.y as u32 / 256;
            let x1 = (patch.x as u32 + patch.w as u32 - 1) / 256;
            let y1 = (patch.y as u32 + patch.h as u32 - 1) / 256;
            tx0 = tx0.min(x0);
            ty0 = ty0.min(y0);
            tx1 = tx1.max(x1);
            ty1 = ty1.max(y1);
        }
        if tx0 <= tx1 && ty0 <= ty1 {
            layer.grid().prewarm_mips_region(tx0..tx1 + 1, ty0..ty1 + 1);
        }
        self.gc_unreachable_layers();
        Some((after, epoch_after, version))
    }

    /// Fill: write an explicit RGBA region as ONE `Pixel` entry, returning
    /// `(after_tiles, epoch, version)`.
    #[allow(clippy::too_many_arguments)] // flat args mirror the pixel-write command struct
    pub fn write_region(
        &mut self,
        layer_id: &str,
        x: i64,
        y: i64,
        w: usize,
        h: usize,
        rgba: Vec<u8>,
    ) -> Option<(Vec<TilePatch>, u64, u64)> {
        // Validate layer and bounds BEFORE opening a history entry, so a failed
        // write leaves no phantom cursor movement.
        if x < 0 || y < 0 || w == 0 || h == 0 {
            return None;
        }
        let w_i64 = i64::try_from(w).ok()?;
        let h_i64 = i64::try_from(h).ok()?;
        let x_end = x.checked_add(w_i64)?;
        let y_end = y.checked_add(h_i64)?;
        let byte_len = w.checked_mul(h)?.checked_mul(4)?;
        if rgba.len() != byte_len {
            return None;
        }

        let (lw, lh) = {
            let layer = self.layers.get(layer_id)?;
            (layer.width as i64, layer.height as i64)
        };
        if x_end > lw || y_end > lh {
            return None;
        }

        const TW: usize = 256;
        let cols = (lw as usize).div_ceil(TW);
        let rows = (lh as usize).div_ceil(TW);
        let tx0 = (x as usize) / TW;
        let ty0 = (y as usize) / TW;
        let tx1 = ((x as usize + w - 1) / TW).min(cols - 1);
        let ty1 = ((y as usize + h - 1) / TW).min(rows - 1);

        let mut after = Vec::new();
        for ty in ty0..=ty1 {
            for tx in tx0..=tx1 {
                let tile_x = (tx * TW) as i64;
                let tile_y = (ty * TW) as i64;
                let tile_w = TW.min(lw as usize - tx * TW);
                let tile_h = TW.min(lh as usize - ty * TW);
                // AFTER = the canonical pre-image with the region span replaced
                // by `rgba`, so a partially covered tile keeps its other pixels.
                let mut a_data = {
                    let layer = self.layers.get(layer_id)?;
                    layer.snapshot_region(tile_x, tile_y, tile_w, tile_h)
                };
                let rx0 = x.max(tile_x);
                let ry0 = y.max(tile_y);
                let rx1 = x_end.min(tile_x + tile_w as i64);
                let ry1 = y_end.min(tile_y + tile_h as i64);
                if rx0 < rx1 && ry0 < ry1 {
                    for row in ry0..ry1 {
                        let t_row = (row - tile_y) as usize;
                        let r_row = (row - y) as usize;
                        let d_off = t_row * tile_w * 4 + ((rx0 - tile_x) as usize) * 4;
                        let s_off = r_row * w * 4 + ((rx0 - x) as usize) * 4;
                        let len = ((rx1 - rx0) as usize) * 4;
                        a_data[d_off..d_off + len].copy_from_slice(&rgba[s_off..s_off + len]);
                    }
                }
                after.push(TilePatch {
                    x: tile_x,
                    y: tile_y,
                    w: tile_w,
                    h: tile_h,
                    data: a_data,
                });
            }
        }
        let written_area = w.saturating_mul(h);
        let result = self.apply_pixel_patch(layer_id, after);
        if written_area >= 256 * 256
            && let Some(layer) = self.layers.get(layer_id)
        {
            layer
                .grid()
                .prewarm_mips_region(tx0 as u32..(tx1 + 1) as u32, ty0 as u32..(ty1 + 1) as u32);
        }
        result
    }

    /// Undo via the unified stream, returning `(layer_id, tiles, epoch,
    /// version)`. The undone node is re-anchored for the next commit.
    #[cfg(test)]
    pub fn undo_pixel(&mut self) -> Option<(String, Vec<TilePatch>, u64, u64)> {
        let res = self.history.undo_pixel().ok()?;
        match res {
            (Some(layer_id), Some(tiles), Some(node)) => {
                let layer = self.layers.get_mut(&layer_id)?;
                layer.set_current(node);
                let epoch_after = layer.bump_epoch();
                Some((layer_id, tiles, epoch_after, self.history.version()))
            }
            _ => None,
        }
    }

    /// Redo via the unified stream. Symmetric to `undo_pixel`.
    #[cfg(test)]
    pub fn redo_pixel(&mut self) -> Option<(String, Vec<TilePatch>, u64, u64)> {
        let res = self.history.redo_pixel().ok()?;
        match res {
            (Some(layer_id), Some(tiles), Some(node)) => {
                let layer = self.layers.get_mut(&layer_id)?;
                layer.set_current(node);
                let epoch_after = layer.bump_epoch();
                Some((layer_id, tiles, epoch_after, self.history.version()))
            }
            _ => None,
        }
    }
}
