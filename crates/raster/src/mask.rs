use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::state_node::TILE;

static NEXT_MASK_BLOCK_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Debug)]
pub struct MaskTileBlock {
    id: u64,
    width: u32,
    height: u32,
    bytes: Arc<[u8]>,
}

impl MaskTileBlock {
    fn new(width: u32, height: u32, bytes: Arc<[u8]>) -> Self {
        debug_assert_eq!(bytes.len(), width as usize * height as usize);
        Self {
            id: NEXT_MASK_BLOCK_ID.fetch_add(1, Ordering::Relaxed),
            width,
            height,
            bytes,
        }
    }

    pub fn id(&self) -> u64 {
        self.id
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    pub fn bytes(&self) -> &Arc<[u8]> {
        &self.bytes
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MaskPatch {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
    pub data: Vec<u8>,
}

impl MaskPatch {
    pub fn new(x: u32, y: u32, w: u32, h: u32, data: Vec<u8>) -> Self {
        Self { x, y, w, h, data }
    }
}

#[derive(Debug)]
pub struct MaskStateNode {
    pub grid: MaskGrid,
    pub epoch: u64,
}

impl MaskStateNode {
    pub fn new(grid: MaskGrid, epoch: u64) -> Self {
        Self { grid, epoch }
    }

    pub fn to_row_major(&self) -> Vec<u8> {
        self.grid.to_row_major()
    }
}

#[derive(Debug, Clone)]
pub struct MaskGrid {
    width: u32,
    height: u32,
    default_value: u8,
    tiles_w: u32,
    tiles_h: u32,
    tiles: Vec<Option<Arc<MaskTileBlock>>>,
}

fn normalize_tile(
    bytes: Vec<u8>,
    width: u32,
    height: u32,
    default_value: u8,
) -> Option<Arc<MaskTileBlock>> {
    if bytes.iter().all(|&byte| byte == default_value) {
        None
    } else {
        Some(Arc::new(MaskTileBlock::new(width, height, bytes.into())))
    }
}

fn same_mask_tile(a: Option<&Arc<MaskTileBlock>>, b: Option<&Arc<MaskTileBlock>>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => Arc::ptr_eq(a, b),
        _ => false,
    }
}

impl MaskGrid {
    pub fn new(width: u32, height: u32, default_value: u8) -> Self {
        let tiles_w = width.div_ceil(TILE);
        let tiles_h = height.div_ceil(TILE);
        let count = tiles_w as usize * tiles_h as usize;
        Self {
            width,
            height,
            default_value,
            tiles_w,
            tiles_h,
            tiles: vec![None; count],
        }
    }

    pub fn from_row_major(
        width: u32,
        height: u32,
        default_value: u8,
        row_major: &[u8],
    ) -> Option<Self> {
        let expected = (width as usize).checked_mul(height as usize)?;
        if row_major.len() != expected {
            return None;
        }
        let mut grid = Self::new(width, height, default_value);
        if width == 0 || height == 0 {
            return Some(grid);
        }
        for ty in 0..grid.tiles_h {
            for tx in 0..grid.tiles_w {
                let (tw, th) = grid.tile_dims(tx, ty);
                let mut tile = Vec::with_capacity(tw as usize * th as usize);
                for row in 0..th {
                    let src = (ty * TILE + row) as usize * width as usize + (tx * TILE) as usize;
                    tile.extend_from_slice(&row_major[src..src + tw as usize]);
                }
                grid.set_tile(tx, ty, tile);
            }
        }
        Some(grid)
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    pub fn default_value(&self) -> u8 {
        self.default_value
    }

    pub fn tiles_w(&self) -> u32 {
        self.tiles_w
    }

    pub fn tiles_h(&self) -> u32 {
        self.tiles_h
    }

    fn index(&self, tx: u32, ty: u32) -> usize {
        ty as usize * self.tiles_w as usize + tx as usize
    }

    pub fn tile_dims(&self, tx: u32, ty: u32) -> (u32, u32) {
        (
            self.width.saturating_sub(tx * TILE).min(TILE),
            self.height.saturating_sub(ty * TILE).min(TILE),
        )
    }

    pub fn tile_block(&self, tx: u32, ty: u32) -> Option<&Arc<MaskTileBlock>> {
        if tx >= self.tiles_w || ty >= self.tiles_h {
            return None;
        }
        self.tiles.get(self.index(tx, ty))?.as_ref()
    }

    pub fn tile_count(&self) -> u64 {
        self.tiles.iter().filter(|tile| tile.is_some()).count() as u64
    }

    pub fn byte_size(&self) -> u64 {
        self.tiles
            .iter()
            .flatten()
            .map(|tile| tile.bytes().len() as u64)
            .sum()
    }

    pub fn is_uniform(&self) -> bool {
        self.tiles.iter().all(Option::is_none)
    }

    pub fn allocations(&self) -> impl Iterator<Item = (usize, u64)> + '_ {
        self.tiles
            .iter()
            .flatten()
            .map(|tile| (tile.bytes().as_ptr() as usize, tile.bytes().len() as u64))
    }

    fn set_tile(&mut self, tx: u32, ty: u32, bytes: Vec<u8>) {
        let index = self.index(tx, ty);
        let (tw, th) = self.tile_dims(tx, ty);
        self.tiles[index] = normalize_tile(bytes, tw, th, self.default_value);
    }

    pub fn pixel_at(&self, x: u32, y: u32) -> u8 {
        if x >= self.width || y >= self.height {
            return self.default_value;
        }
        let (tx, ty) = (x / TILE, y / TILE);
        let Some(block) = self.tile_block(tx, ty) else {
            return self.default_value;
        };
        let (tw, _) = self.tile_dims(tx, ty);
        let offset = (y % TILE) as usize * tw as usize + (x % TILE) as usize;
        block
            .bytes()
            .get(offset)
            .copied()
            .unwrap_or(self.default_value)
    }

    pub fn read_region(&self, x: u32, y: u32, w: u32, h: u32) -> Vec<u8> {
        let Some(len) = (w as usize).checked_mul(h as usize) else {
            return Vec::new();
        };
        let mut out = vec![self.default_value; len];
        if w == 0 || h == 0 || self.is_uniform() {
            return out;
        }
        for row in 0..h {
            let Some(gy) = y.checked_add(row) else {
                break;
            };
            if gy >= self.height {
                break;
            }
            let row_start = row as usize * w as usize;
            let mut col = 0u32;
            while col < w {
                let Some(gx) = x.checked_add(col) else {
                    break;
                };
                if gx >= self.width {
                    break;
                }
                let tx = gx / TILE;
                let ty = gy / TILE;
                let local_x = gx % TILE;
                let (tw, _) = self.tile_dims(tx, ty);
                let run = (tw - local_x).min(w - col);
                if let Some(block) = self.tile_block(tx, ty) {
                    let src = (gy % TILE) as usize * tw as usize + local_x as usize;
                    let dst = row_start + col as usize;
                    if let (Some(src_slice), Some(dst_slice)) = (
                        block.bytes().get(src..src + run as usize),
                        out.get_mut(dst..dst + run as usize),
                    ) {
                        dst_slice.copy_from_slice(src_slice);
                    }
                }
                col += run;
            }
        }
        out
    }

    pub fn write_region(&mut self, x: u32, y: u32, w: u32, h: u32, data: &[u8]) -> bool {
        let Some(expected) = (w as usize).checked_mul(h as usize) else {
            return false;
        };
        if data.len() != expected {
            return false;
        }
        if w == 0 || h == 0 {
            return true;
        }
        let Some(right) = x.checked_add(w) else {
            return false;
        };
        let Some(bottom) = y.checked_add(h) else {
            return false;
        };
        if right > self.width || bottom > self.height {
            return false;
        }
        let tx0 = x / TILE;
        let ty0 = y / TILE;
        let tx1 = (right - 1) / TILE;
        let ty1 = (bottom - 1) / TILE;
        for ty in ty0..=ty1 {
            for tx in tx0..=tx1 {
                let (tw, th) = self.tile_dims(tx, ty);
                let (tile_x, tile_y) = (tx * TILE, ty * TILE);
                let rx0 = x.max(tile_x);
                let ry0 = y.max(tile_y);
                let rx1 = right.min(tile_x + tw);
                let ry1 = bottom.min(tile_y + th);
                if rx0 >= rx1 || ry0 >= ry1 {
                    continue;
                }
                let span = (rx1 - rx0) as usize;
                if rx0 == tile_x && ry0 == tile_y && rx1 == tile_x + tw && ry1 == tile_y + th {
                    let mut bytes = Vec::with_capacity(tw as usize * th as usize);
                    for row in ry0..ry1 {
                        let src = (row - y) as usize * w as usize + (rx0 - x) as usize;
                        bytes.extend_from_slice(&data[src..src + span]);
                    }
                    self.set_tile(tx, ty, bytes);
                    continue;
                }
                let mut bytes = match self.tile_block(tx, ty) {
                    Some(block) => block.bytes().to_vec(),
                    None => vec![self.default_value; tw as usize * th as usize],
                };
                for row in ry0..ry1 {
                    let dst = (row - tile_y) as usize * tw as usize + (rx0 - tile_x) as usize;
                    let src = (row - y) as usize * w as usize + (rx0 - x) as usize;
                    bytes[dst..dst + span].copy_from_slice(&data[src..src + span]);
                }
                self.set_tile(tx, ty, bytes);
            }
        }
        true
    }

    pub fn apply_patch(&self, patch: &MaskPatch) -> Option<Self> {
        let mut next = self.clone();
        if !next.write_region(patch.x, patch.y, patch.w, patch.h, &patch.data) {
            return None;
        }
        Some(next)
    }

    pub fn cow_batch(&self, patches: &[MaskPatch]) -> Option<Self> {
        let mut next = self.clone();
        for patch in patches {
            if !next.write_region(patch.x, patch.y, patch.w, patch.h, &patch.data) {
                return None;
            }
        }
        Some(next)
    }

    pub fn to_row_major(&self) -> Vec<u8> {
        self.read_region(0, 0, self.width, self.height)
    }

    pub fn delta_bytes(&self, other: &Self) -> u64 {
        let same_shape = (self.width, self.height, self.default_value)
            == (other.width, other.height, other.default_value);
        self.tiles
            .iter()
            .enumerate()
            .filter(|(index, tile)| {
                let theirs = if same_shape {
                    other.tiles.get(*index)
                } else {
                    None
                };
                !same_mask_tile(tile.as_ref(), theirs.and_then(|tile| tile.as_ref()))
            })
            .map(|(_, tile)| tile.as_ref().map_or(0, |tile| tile.bytes().len() as u64))
            .sum()
    }

    pub fn crop(&self, x: i64, y: i64, width: u32, height: u32) -> Self {
        if width == 0 || height == 0 || self.is_uniform() {
            return Self::new(width, height, self.default_value);
        }
        let mut out = vec![self.default_value; width as usize * height as usize];
        for row in 0..height {
            let src_y = y + i64::from(row);
            if src_y < 0 || src_y >= i64::from(self.height) {
                continue;
            }
            for col in 0..width {
                let src_x = x + i64::from(col);
                if src_x < 0 || src_x >= i64::from(self.width) {
                    continue;
                }
                out[row as usize * width as usize + col as usize] =
                    self.pixel_at(src_x as u32, src_y as u32);
            }
        }
        Self::from_row_major(width, height, self.default_value, &out)
            .unwrap_or_else(|| Self::new(width, height, self.default_value))
    }

    pub fn resize_nearest(&self, new_width: u32, new_height: u32) -> Self {
        if new_width == 0
            || new_height == 0
            || self.width == 0
            || self.height == 0
            || self.is_uniform()
        {
            return Self::new(new_width, new_height, self.default_value);
        }
        let mut out = vec![self.default_value; new_width as usize * new_height as usize];
        for y in 0..new_height {
            let sy = ((u64::from(y) * u64::from(self.height)) / u64::from(new_height)) as u32;
            for x in 0..new_width {
                let sx = ((u64::from(x) * u64::from(self.width)) / u64::from(new_width)) as u32;
                out[y as usize * new_width as usize + x as usize] = self.pixel_at(sx, sy);
            }
        }
        Self::from_row_major(new_width, new_height, self.default_value, &out)
            .unwrap_or_else(|| Self::new(new_width, new_height, self.default_value))
    }

    pub fn remap_90_cw(&self) -> Self {
        let (new_w, new_h) = (self.height, self.width);
        if new_w == 0 || new_h == 0 || self.is_uniform() {
            return Self::new(new_w, new_h, self.default_value);
        }
        let mut out = vec![self.default_value; new_w as usize * new_h as usize];
        for ny in 0..new_h {
            for nx in 0..new_w {
                let sx = ny;
                let sy = self.height - 1 - nx;
                out[ny as usize * new_w as usize + nx as usize] = self.pixel_at(sx, sy);
            }
        }
        Self::from_row_major(new_w, new_h, self.default_value, &out)
            .unwrap_or_else(|| Self::new(new_w, new_h, self.default_value))
    }

    pub fn remap_90_ccw(&self) -> Self {
        let (new_w, new_h) = (self.height, self.width);
        if new_w == 0 || new_h == 0 || self.is_uniform() {
            return Self::new(new_w, new_h, self.default_value);
        }
        let mut out = vec![self.default_value; new_w as usize * new_h as usize];
        for ny in 0..new_h {
            for nx in 0..new_w {
                let sx = self.width - 1 - ny;
                let sy = nx;
                out[ny as usize * new_w as usize + nx as usize] = self.pixel_at(sx, sy);
            }
        }
        Self::from_row_major(new_w, new_h, self.default_value, &out)
            .unwrap_or_else(|| Self::new(new_w, new_h, self.default_value))
    }

    pub fn remap_180(&self) -> Self {
        if self.width == 0 || self.height == 0 || self.is_uniform() {
            return Self::new(self.width, self.height, self.default_value);
        }
        let mut out = vec![self.default_value; self.width as usize * self.height as usize];
        for ny in 0..self.height {
            for nx in 0..self.width {
                out[ny as usize * self.width as usize + nx as usize] =
                    self.pixel_at(self.width - 1 - nx, self.height - 1 - ny);
            }
        }
        Self::from_row_major(self.width, self.height, self.default_value, &out)
            .unwrap_or_else(|| Self::new(self.width, self.height, self.default_value))
    }

    pub fn flip_horizontal(&self) -> Self {
        if self.width == 0 || self.height == 0 || self.is_uniform() {
            return Self::new(self.width, self.height, self.default_value);
        }
        let mut out = vec![self.default_value; self.width as usize * self.height as usize];
        for ny in 0..self.height {
            for nx in 0..self.width {
                out[ny as usize * self.width as usize + nx as usize] =
                    self.pixel_at(self.width - 1 - nx, ny);
            }
        }
        Self::from_row_major(self.width, self.height, self.default_value, &out)
            .unwrap_or_else(|| Self::new(self.width, self.height, self.default_value))
    }

    pub fn flip_vertical(&self) -> Self {
        if self.width == 0 || self.height == 0 || self.is_uniform() {
            return Self::new(self.width, self.height, self.default_value);
        }
        let mut out = vec![self.default_value; self.width as usize * self.height as usize];
        for ny in 0..self.height {
            for nx in 0..self.width {
                out[ny as usize * self.width as usize + nx as usize] =
                    self.pixel_at(nx, self.height - 1 - ny);
            }
        }
        Self::from_row_major(self.width, self.height, self.default_value, &out)
            .unwrap_or_else(|| Self::new(self.width, self.height, self.default_value))
    }
}

pub struct MaskLayer {
    pub width: u32,
    pub height: u32,
    current: Arc<MaskStateNode>,
    epoch: u64,
}

impl MaskLayer {
    pub fn new(width: u32, height: u32, default_value: u8) -> Self {
        Self {
            width,
            height,
            current: Arc::new(MaskStateNode::new(
                MaskGrid::new(width, height, default_value),
                0,
            )),
            epoch: 0,
        }
    }

    pub fn from_row_major(
        width: u32,
        height: u32,
        default_value: u8,
        bytes: &[u8],
    ) -> Option<Self> {
        let grid = MaskGrid::from_row_major(width, height, default_value, bytes)?;
        Some(Self {
            width,
            height,
            current: Arc::new(MaskStateNode::new(grid, 0)),
            epoch: 0,
        })
    }

    pub fn from_state(state: Arc<MaskStateNode>) -> Self {
        Self {
            width: state.grid.width(),
            height: state.grid.height(),
            current: state,
            epoch: 0,
        }
    }

    pub fn grid(&self) -> &MaskGrid {
        &self.current.grid
    }

    pub fn current_state(&self) -> Arc<MaskStateNode> {
        Arc::clone(&self.current)
    }

    pub fn set_current(&mut self, node: Arc<MaskStateNode>) {
        self.width = node.grid.width();
        self.height = node.grid.height();
        self.current = node;
    }

    pub fn cow_patch(
        &mut self,
        patch: &MaskPatch,
        epoch: u64,
    ) -> Option<(Arc<MaskStateNode>, Arc<MaskStateNode>)> {
        let before = Arc::clone(&self.current);
        let next_grid = before.grid.apply_patch(patch)?;
        let after = Arc::new(MaskStateNode::new(next_grid, epoch));
        self.current = Arc::clone(&after);
        Some((before, after))
    }

    pub fn cow_batch(
        &mut self,
        patches: &[MaskPatch],
        epoch: u64,
    ) -> Option<(Arc<MaskStateNode>, Arc<MaskStateNode>)> {
        let before = Arc::clone(&self.current);
        let next_grid = before.grid.cow_batch(patches)?;
        let after = Arc::new(MaskStateNode::new(next_grid, epoch));
        self.current = Arc::clone(&after);
        Some((before, after))
    }

    pub fn pixel_at(&self, x: u32, y: u32) -> u8 {
        self.current.grid.pixel_at(x, y)
    }

    pub fn read_region(&self, x: u32, y: u32, w: u32, h: u32) -> Vec<u8> {
        self.current.grid.read_region(x, y, w, h)
    }

    pub fn to_row_major(&self) -> Vec<u8> {
        self.current.grid.to_row_major()
    }

    pub fn epoch(&self) -> u64 {
        self.epoch
    }

    pub fn bump_epoch(&mut self) -> u64 {
        self.epoch += 1;
        self.epoch
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uniform_reveal_and_hide_masks_allocate_zero_bytes() {
        let reveal = MaskGrid::new(1024, 768, 255);
        assert_eq!(reveal.tile_count(), 0);
        assert_eq!(reveal.byte_size(), 0);
        assert!(reveal.is_uniform());
        assert_eq!(reveal.pixel_at(0, 0), 255);
        assert_eq!(reveal.pixel_at(1023, 767), 255);
        assert_eq!(reveal.pixel_at(5000, 5000), 255);

        let hide = MaskGrid::new(1024, 768, 0);
        assert_eq!(hide.tile_count(), 0);
        assert_eq!(hide.byte_size(), 0);
        assert!(hide.is_uniform());
        assert_eq!(hide.pixel_at(100, 100), 0);
    }

    #[test]
    fn overwriting_tile_back_to_default_collapses_to_zero_bytes() {
        let mut grid = MaskGrid::new(300, 300, 255);
        assert!(grid.write_region(10, 10, 4, 4, &[0u8; 16]));
        assert_eq!(grid.tile_count(), 1);
        assert_eq!(grid.byte_size(), 256 * 256);
        assert!(!grid.is_uniform());
        assert_eq!(grid.pixel_at(10, 10), 0);
        assert_eq!(grid.pixel_at(9, 10), 255);

        assert!(grid.write_region(10, 10, 4, 4, &[255u8; 16]));
        assert_eq!(grid.tile_count(), 0);
        assert_eq!(grid.byte_size(), 0);
        assert!(grid.is_uniform());
    }

    #[test]
    fn cow_patch_shares_untouched_tiles_and_supports_undo() {
        let mut layer = MaskLayer::new(512, 256, 255);
        let patch_a = MaskPatch::new(0, 0, 2, 2, vec![10, 20, 30, 40]);
        let (before_a, after_a) = layer.cow_patch(&patch_a, 1).unwrap();
        assert_eq!(before_a.grid.tile_count(), 0);
        assert_eq!(after_a.grid.tile_count(), 1);

        let patch_b = MaskPatch::new(260, 0, 2, 2, vec![50, 60, 70, 80]);
        let (before_b, after_b) = layer.cow_patch(&patch_b, 2).unwrap();
        assert_eq!(after_b.grid.tile_count(), 2);
        assert!(Arc::ptr_eq(
            before_b.grid.tile_block(0, 0).unwrap(),
            after_b.grid.tile_block(0, 0).unwrap(),
        ));
        assert_eq!(layer.pixel_at(260, 0), 50);

        layer.set_current(before_b);
        assert_eq!(layer.pixel_at(260, 0), 255);
        assert_eq!(layer.pixel_at(0, 0), 10);
    }

    #[test]
    fn out_of_bounds_or_mismatched_writes_are_rejected_without_panic() {
        let mut grid = MaskGrid::new(16, 16, 255);
        assert!(!grid.write_region(15, 0, 2, 1, &[0, 0]));
        assert!(!grid.write_region(0, 0, 2, 2, &[0, 0, 0]));
        assert!(grid.is_uniform());
    }

    #[test]
    fn crop_resize_and_orientation_remaps_match_expected_pixels() {
        let bytes = vec![1, 2, 3, 4, 5, 6];
        let grid = MaskGrid::from_row_major(3, 2, 0, &bytes).unwrap();
        assert_eq!(grid.to_row_major(), bytes);

        let cropped = grid.crop(1, 0, 3, 2);
        assert_eq!(cropped.to_row_major(), vec![2, 3, 0, 5, 6, 0]);

        let resized = grid.resize_nearest(6, 4);
        assert_eq!(resized.width(), 6);
        assert_eq!(resized.height(), 4);
        assert_eq!(resized.pixel_at(0, 0), 1);
        assert_eq!(resized.pixel_at(5, 3), 6);

        let cw = grid.remap_90_cw();
        assert_eq!((cw.width(), cw.height()), (2, 3));
        assert_eq!(cw.to_row_major(), vec![4, 1, 5, 2, 6, 3]);

        let ccw = grid.remap_90_ccw();
        assert_eq!((ccw.width(), ccw.height()), (2, 3));
        assert_eq!(ccw.to_row_major(), vec![3, 6, 2, 5, 1, 4]);

        let r180 = grid.remap_180();
        assert_eq!(r180.to_row_major(), vec![6, 5, 4, 3, 2, 1]);

        let fh = grid.flip_horizontal();
        assert_eq!(fh.to_row_major(), vec![3, 2, 1, 6, 5, 4]);

        let fv = grid.flip_vertical();
        assert_eq!(fv.to_row_major(), vec![4, 5, 6, 1, 2, 3]);
    }
}
