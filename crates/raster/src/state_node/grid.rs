use std::sync::Arc;

use super::TILE;

/// Sparse copy-on-write tile grid: the canonical pixel storage of one layer.
///
/// `tiles` is indexed `ty * tiles_w + tx`. A `None` entry is an all-zero
/// transparent tile and holds no bytes, so a blank layer costs nothing beyond
/// the grid vector itself.
#[derive(Debug, Clone)]
pub struct TileGrid {
    width: u32,
    height: u32,
    tiles_w: u32,
    tiles_h: u32,
    tiles: Vec<Option<Arc<[u8]>>>,
}

/// A tile is stored only when it holds at least one non-zero byte; an
/// all-zero tile is the same as an absent one.
fn normalize(bytes: Vec<u8>) -> Option<Arc<[u8]>> {
    if bytes.iter().all(|&byte| byte == 0) {
        None
    } else {
        Some(bytes.into())
    }
}

fn same_tile(a: Option<&Arc<[u8]>>, b: Option<&Arc<[u8]>>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => Arc::ptr_eq(a, b),
        _ => false,
    }
}

impl TileGrid {
    pub fn new(width: u32, height: u32) -> Self {
        let tiles_w = width.div_ceil(TILE);
        let tiles_h = height.div_ceil(TILE);
        let count = tiles_w as usize * tiles_h as usize;
        Self {
            width,
            height,
            tiles_w,
            tiles_h,
            tiles: vec![None; count],
        }
    }

    pub fn from_row_major(width: u32, height: u32, row_major: &[u8]) -> Self {
        assert_eq!(
            row_major.len(),
            width as usize * height as usize * 4,
            "row-major len"
        );
        let mut grid = Self::new(width, height);
        for ty in 0..grid.tiles_h {
            for tx in 0..grid.tiles_w {
                let (tw, th) = grid.tile_dims(tx, ty);
                let mut tile = Vec::with_capacity(tw as usize * th as usize * 4);
                for row in 0..th {
                    let src =
                        (((ty * TILE + row) as usize) * width as usize + (tx * TILE) as usize) * 4;
                    tile.extend_from_slice(&row_major[src..src + tw as usize * 4]);
                }
                grid.set_tile(tx, ty, tile);
            }
        }
        grid
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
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

    /// Clipped pixel size of one tile.
    pub fn tile_dims(&self, tx: u32, ty: u32) -> (u32, u32) {
        (
            self.width.saturating_sub(tx * TILE).min(TILE),
            self.height.saturating_sub(ty * TILE).min(TILE),
        )
    }

    /// The stored bytes of one tile, or `None` when the tile is blank.
    pub fn tile(&self, tx: u32, ty: u32) -> Option<&Arc<[u8]>> {
        self.tiles.get(self.index(tx, ty))?.as_ref()
    }

    /// Number of stored (non-blank) tiles.
    pub fn tile_count(&self) -> u64 {
        self.tiles.iter().filter(|tile| tile.is_some()).count() as u64
    }

    /// Pixel bytes actually held by stored tiles.
    pub fn allocated_bytes(&self) -> u64 {
        self.tiles
            .iter()
            .flatten()
            .map(|tile| tile.len() as u64)
            .sum()
    }

    /// Every stored tile as `(identity, byte length)`, where identity is the
    /// shared `Arc` allocation address.
    pub fn allocations(&self) -> impl Iterator<Item = (usize, u64)> + '_ {
        self.tiles
            .iter()
            .flatten()
            .map(|tile| (tile.as_ptr() as usize, tile.len() as u64))
    }

    fn set_tile(&mut self, tx: u32, ty: u32, bytes: Vec<u8>) {
        let index = self.index(tx, ty);
        self.tiles[index] = normalize(bytes);
    }

    /// The pixel at `(x, y)`; out-of-bounds reads are transparent.
    pub fn pixel_at(&self, x: u32, y: u32) -> [u8; 4] {
        if x >= self.width || y >= self.height {
            return [0; 4];
        }
        let (tx, ty) = (x / TILE, y / TILE);
        let Some(tile) = self.tile(tx, ty) else {
            return [0; 4];
        };
        let (tw, _) = self.tile_dims(tx, ty);
        let offset = ((y % TILE) as usize * tw as usize + (x % TILE) as usize) * 4;
        tile[offset..offset + 4].try_into().unwrap_or([0; 4])
    }

    /// Copy a region into `out` (`w * h * 4` bytes). Regions outside the layer
    /// read as transparent, so a caller may pass a clipped-window union.
    pub fn read_region_into(&self, x: u32, y: u32, w: u32, h: u32, out: &mut [u8]) {
        assert_eq!(out.len(), w as usize * h as usize * 4, "region len");
        out.fill(0);
        if w == 0 || h == 0 {
            return;
        }
        for row in 0..h {
            self.read_row_into(x, y + row, w, &mut out[row as usize * w as usize * 4..]);
        }
    }

    /// Copy one row segment into the start of `out` (`w * 4` bytes used).
    /// Blank tiles are skipped without a copy.
    pub fn read_row_into(&self, x: u32, y: u32, w: u32, out: &mut [u8]) {
        if y >= self.height {
            out[..w as usize * 4].fill(0);
            return;
        }
        let mut col = 0usize;
        while col < w as usize {
            let gx = x as usize + col;
            if gx >= self.width as usize {
                out[col * 4..w as usize * 4].fill(0);
                return;
            }
            let tx = gx as u32 / TILE;
            let local_x = gx as u32 % TILE;
            let (tw, _) = self.tile_dims(tx, y / TILE);
            let span = (tw as usize - local_x as usize).min(w as usize - col);
            if let Some(tile) = self.tile(tx, y / TILE) {
                let src = ((y % TILE) as usize * tw as usize + local_x as usize) * 4;
                out[col * 4..(col + span) * 4].copy_from_slice(&tile[src..src + span * 4]);
            } else {
                out[col * 4..(col + span) * 4].fill(0);
            }
            col += span;
        }
    }

    /// One clipped tile's bytes, zero-filled when the tile is blank.
    pub fn read_tile(&self, tx: u32, ty: u32) -> Vec<u8> {
        let (tw, th) = self.tile_dims(tx, ty);
        match self.tile(tx, ty) {
            Some(tile) => tile.to_vec(),
            None => vec![0u8; tw as usize * th as usize * 4],
        }
    }

    pub fn read_region(&self, x: u32, y: u32, w: u32, h: u32) -> Vec<u8> {
        let mut out = vec![0u8; w as usize * h as usize * 4];
        self.read_region_into(x, y, w, h, &mut out);
        out
    }

    /// Overlay a region and normalize every touched tile. A tile that becomes
    /// all-zero is dropped, so erasing a full tile frees its bytes.
    pub fn write_region(&mut self, x: u32, y: u32, w: u32, h: u32, data: &[u8]) {
        assert_eq!(data.len(), w as usize * h as usize * 4, "region data len");
        if w == 0 || h == 0 {
            return;
        }
        assert!(
            x.checked_add(w).is_some_and(|right| right <= self.width)
                && y.checked_add(h).is_some_and(|bottom| bottom <= self.height),
            "region out of layer bounds"
        );
        let tx0 = x / TILE;
        let ty0 = y / TILE;
        let tx1 = (x + w - 1) / TILE;
        let ty1 = (y + h - 1) / TILE;
        for ty in ty0..=ty1 {
            for tx in tx0..=tx1 {
                let (tw, th) = self.tile_dims(tx, ty);
                let (tile_x, tile_y) = (tx * TILE, ty * TILE);
                let rx0 = x.max(tile_x);
                let ry0 = y.max(tile_y);
                let rx1 = (x + w).min(tile_x + tw);
                let ry1 = (y + h).min(tile_y + th);
                if rx0 >= rx1 || ry0 >= ry1 {
                    continue;
                }
                let mut bytes = match self.tile(tx, ty) {
                    Some(tile) => tile.to_vec(),
                    None => vec![0u8; tw as usize * th as usize * 4],
                };
                for row in ry0..ry1 {
                    let tile_row = (row - tile_y) as usize;
                    let region_row = (row - y) as usize;
                    let dst = tile_row * tw as usize * 4 + ((rx0 - tile_x) as usize) * 4;
                    let src = region_row * w as usize * 4 + ((rx0 - x) as usize) * 4;
                    let len = ((rx1 - rx0) as usize) * 4;
                    bytes[dst..dst + len].copy_from_slice(&data[src..src + len]);
                }
                self.set_tile(tx, ty, bytes);
            }
        }
    }

    /// Copy-on-write one batch of change regions: untouched tiles keep their
    /// `Arc` identity, every touched tile is re-normalized.
    pub fn cow_batch(&self, changes: &[super::RegionChange]) -> Self {
        let mut grid = self.clone();
        for change in changes {
            assert!(change.w > 0 && change.h > 0, "empty change region");
            grid.write_region(change.x, change.y, change.w, change.h, &change.data);
        }
        grid
    }

    pub fn to_row_major(&self) -> Vec<u8> {
        self.read_region(0, 0, self.width, self.height)
    }

    /// Dirty tile patches that turn a reader of `self` into a reader of `other`.
    /// Tiles present in `self` but blank in `other` emit a zero patch, so a
    /// display that applies the patches clears erased tiles.
    pub fn delta_patches(&self, other: &Self) -> Vec<crate::tile::TilePatch> {
        let same_shape = (self.width, self.height) == (other.width, other.height);
        let mut patches = Vec::new();
        for ty in 0..self.tiles_h {
            for tx in 0..self.tiles_w {
                let mine = self.tile(tx, ty);
                let theirs = if same_shape { other.tile(tx, ty) } else { None };
                if same_shape && same_tile(mine, theirs) {
                    continue;
                }
                let (tw, th) = self.tile_dims(tx, ty);
                let data = match mine {
                    Some(tile) => tile.to_vec(),
                    None => vec![0u8; tw as usize * th as usize * 4],
                };
                patches.push(crate::tile::TilePatch {
                    x: (tx * TILE) as i64,
                    y: (ty * TILE) as i64,
                    w: tw as usize,
                    h: th as usize,
                    data,
                });
            }
        }
        patches
    }

    /// Byte size of the tiles `self` holds that `other` does not share.
    pub fn delta_bytes(&self, other: &Self) -> u64 {
        let same_shape = (self.width, self.height) == (other.width, other.height);
        self.tiles
            .iter()
            .enumerate()
            .filter(|(index, tile)| {
                let theirs = if same_shape {
                    other.tiles.get(*index)
                } else {
                    None
                };
                !same_tile(tile.as_ref(), theirs.and_then(|tile| tile.as_ref()))
            })
            .map(|(_, tile)| tile.as_ref().map_or(0, |tile| tile.len() as u64))
            .sum()
    }
}
