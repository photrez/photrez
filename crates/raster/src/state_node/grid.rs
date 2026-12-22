use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};

use super::TILE;

/// Lazily built display mip levels below LOD 0: 1/2, 1/4, 1/8.
pub const MIP_LEVELS: usize = 3;

/// Never reused, so a display cache can key on it after the block drops.
static NEXT_BLOCK_ID: AtomicU64 = AtomicU64::new(1);

/// One stored tile: the canonical LOD 0 bytes plus lazily built display mips.
///
/// The mips are derived display accelerators. LOD 0 stays the only canonical
/// byte source for commit, save, export, print, and byte accounting.
#[derive(Debug)]
pub struct TileBlock {
    id: u64,
    width: u32,
    height: u32,
    lod0: Arc<[u8]>,
    mips: [OnceLock<Box<[u8]>>; MIP_LEVELS],
}

impl TileBlock {
    fn new(width: u32, height: u32, bytes: Arc<[u8]>) -> Self {
        debug_assert_eq!(bytes.len(), width as usize * height as usize * 4);
        Self {
            id: NEXT_BLOCK_ID.fetch_add(1, Ordering::Relaxed),
            width,
            height,
            lod0: bytes,
            mips: std::array::from_fn(|_| OnceLock::new()),
        }
    }

    /// Monotonic identity for display caches. Unlike an address it is never
    /// reused after this block drops.
    pub fn id(&self) -> u64 {
        self.id
    }

    /// The canonical LOD 0 bytes.
    pub fn lod0(&self) -> &Arc<[u8]> {
        &self.lod0
    }

    /// Clipped size of one mip level. LOD 0 is the tile itself.
    pub fn mip_dims(&self, lod: u32) -> (u32, u32) {
        let scale = 1u32 << lod.min(31);
        (self.width.div_ceil(scale), self.height.div_ceil(scale))
    }

    /// One mip level's bytes, built on first read. `None` for an invalid level.
    ///
    /// Each level averages 2x2 pixels of the level above it in premultiplied
    /// space and stores the result straight-alpha, like LOD 0.
    pub fn mip(&self, lod: u32) -> Option<&[u8]> {
        if lod == 0 {
            return Some(&self.lod0);
        }
        let index = usize::try_from(lod - 1).ok()?;
        let cell = self.mips.get(index)?;
        Some(cell.get_or_init(|| self.build_mip(lod).into_boxed_slice()))
    }

    fn build_mip(&self, lod: u32) -> Vec<u8> {
        let (dw, dh) = self.mip_dims(lod);
        let (dw, dh) = (dw as usize, dh as usize);
        let (sw, sh, source, source_scale) = if lod == 1 {
            (self.width as usize, self.height as usize, &self.lod0[..], 1)
        } else {
            let (sw, sh) = self.mip_dims(lod - 1);
            (
                sw as usize,
                sh as usize,
                self.mip(lod - 1).unwrap_or(&[]),
                1u32 << (lod - 1),
            )
        };
        box_halve(
            source,
            sw,
            sh,
            dw,
            dh,
            source_scale,
            (self.width, self.height),
        )
    }

    /// Bytes held by the mip levels that have been built.
    pub fn mip_bytes(&self) -> u64 {
        self.mips
            .iter()
            .filter_map(OnceLock::get)
            .map(|mip| mip.len() as u64)
            .sum()
    }

    /// Whether one mip level has already been built.
    pub fn mip_initialized(&self, lod: u32) -> bool {
        lod.checked_sub(1)
            .and_then(|index| self.mips.get(index as usize))
            .is_some_and(|cell| cell.get().is_some())
    }
}

/// Halve a tile with a 2x2 box average. Odd edges average the pixels that exist.
/// The average happens in premultiplied space and is stored straight, which is
/// the form both the compositor and the preview filter read.
///
/// `source_scale` is the canonical pixel span of one source cell before
/// clipping, so a clipped edge cell counts only the pixels it really covers.
fn box_halve(
    source: &[u8],
    sw: usize,
    sh: usize,
    dw: usize,
    dh: usize,
    source_scale: u32,
    full: (u32, u32),
) -> Vec<u8> {
    let (full_w, full_h) = (full.0 as usize, full.1 as usize);
    let mut out = vec![0u8; dw * dh * 4];
    for y in 0..dh {
        let sy0 = y * 2;
        let sy1 = (y * 2 + 2).min(sh);
        for x in 0..dw {
            let sx0 = x * 2;
            let sx1 = (x * 2 + 2).min(sw);
            let mut color = [0u64; 3];
            let mut alpha = 0u64;
            let mut weight = 0u64;
            for sy in sy0..sy1 {
                let span_y = (((sy as u32 + 1) * source_scale).min(full_h as u32)
                    - sy as u32 * source_scale) as u64;
                for sx in sx0..sx1 {
                    let span_x = (((sx as u32 + 1) * source_scale).min(full_w as u32)
                        - sx as u32 * source_scale) as u64;
                    let cell = span_x * span_y;
                    let at = (sy * sw + sx) * 4;
                    let pixel = crate::paint::raster::premul_pixel(&source[at..at + 4]);
                    for channel in 0..3 {
                        color[channel] += pixel[channel] as u64 * cell;
                    }
                    alpha += pixel[3] as u64 * cell;
                    weight += cell;
                }
            }
            let at = (y * dw + x) * 4;
            out[at + 3] = ((alpha + weight / 2) / weight) as u8;
            for channel in 0..3 {
                out[at + channel] = (color[channel] * 255 + alpha / 2)
                    .checked_div(alpha)
                    .unwrap_or(0)
                    .min(255) as u8;
            }
        }
    }
    out
}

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
    tiles: Vec<Option<Arc<TileBlock>>>,
}

/// A tile is stored only when it holds at least one non-zero byte; an
/// all-zero tile is the same as an absent one.
fn normalize(bytes: Vec<u8>, width: u32, height: u32) -> Option<Arc<TileBlock>> {
    if bytes.iter().all(|&byte| byte == 0) {
        None
    } else {
        Some(Arc::new(TileBlock::new(width, height, bytes.into())))
    }
}

fn same_tile(a: Option<&Arc<TileBlock>>, b: Option<&Arc<TileBlock>>) -> bool {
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

    /// The canonical LOD 0 bytes of one tile, or `None` when the tile is blank.
    pub fn tile(&self, tx: u32, ty: u32) -> Option<&Arc<[u8]>> {
        self.tile_block(tx, ty).map(|block| block.lod0())
    }

    /// The shared tile block of one tile, or `None` when the tile is blank.
    pub fn tile_block(&self, tx: u32, ty: u32) -> Option<&Arc<TileBlock>> {
        self.tiles.get(self.index(tx, ty))?.as_ref()
    }

    /// Build LOD 1..3 mips for every stored tile, in parallel on large grids.
    pub fn prewarm_mips(&self) {
        self.prewarm_mips_region(0..self.tiles_w(), 0..self.tiles_h());
    }

    /// Build LOD 1..3 mips for the stored tiles inside one tile-aligned region.
    pub fn prewarm_mips_region(&self, tile_x: std::ops::Range<u32>, tile_y: std::ops::Range<u32>) {
        let tx1 = tile_x.end.min(self.tiles_w());
        let ty1 = tile_y.end.min(self.tiles_h());
        let tiles: Vec<(u32, u32)> = (tile_y.start.min(ty1)..ty1)
            .flat_map(|ty| (tile_x.start.min(tx1)..tx1).map(move |tx| (tx, ty)))
            .filter(|(tx, ty)| self.tile_block(*tx, *ty).is_some())
            .collect();
        if self.width <= TILE && self.height <= TILE {
            for (tx, ty) in tiles {
                for lod in 1..=3 {
                    let _ = self.tile_lod(tx, ty, lod);
                }
            }
            return;
        }
        crate::parallel::scoped_map(&tiles, crate::parallel::bounded_workers(), |(tx, ty)| {
            for lod in 1..=3 {
                let _ = self.tile_lod(*tx, *ty, lod);
            }
        });
    }

    /// One mip level's bytes of one tile, built on first read. `None` when the
    /// tile is blank or the level is invalid.
    pub fn tile_lod(&self, tx: u32, ty: u32, lod: u32) -> Option<&[u8]> {
        self.tile_block(tx, ty)?.mip(lod)
    }

    /// Number of stored (non-blank) tiles.
    pub fn tile_count(&self) -> u64 {
        self.tiles.iter().filter(|tile| tile.is_some()).count() as u64
    }

    /// Pixel bytes actually held by stored LOD 0 tiles. Mips are display-only
    /// and reported separately by [`TileGrid::mip_bytes`].
    pub fn allocated_bytes(&self) -> u64 {
        self.tiles
            .iter()
            .flatten()
            .map(|tile| tile.lod0().len() as u64)
            .sum()
    }

    /// Bytes held by the mip levels that have been built. Derived display
    /// memory, never part of the canonical store.
    pub fn mip_bytes(&self) -> u64 {
        self.tiles
            .iter()
            .flatten()
            .map(|tile| tile.mip_bytes())
            .sum()
    }

    /// Every stored LOD 0 tile as `(identity, byte length)`, where identity is
    /// the shared `Arc` allocation address.
    pub fn allocations(&self) -> impl Iterator<Item = (usize, u64)> + '_ {
        self.tiles
            .iter()
            .flatten()
            .map(|tile| (tile.lod0().as_ptr() as usize, tile.lod0().len() as u64))
    }

    /// Grid width at one mip level.
    pub fn mip_width(&self, lod: u32) -> u32 {
        self.width.div_ceil(1u32 << lod.min(31))
    }

    /// Grid height at one mip level.
    pub fn mip_height(&self, lod: u32) -> u32 {
        self.height.div_ceil(1u32 << lod.min(31))
    }

    fn set_tile(&mut self, tx: u32, ty: u32, bytes: Vec<u8>) {
        let index = self.index(tx, ty);
        let (tw, th) = self.tile_dims(tx, ty);
        self.tiles[index] = normalize(bytes, tw, th);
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

    /// The mip pixel at `(x, y)`; out-of-bounds reads are transparent. A blank
    /// tile is skipped in `O(1)`.
    pub fn pixel_at_lod(&self, lod: u32, x: u32, y: u32) -> [u8; 4] {
        if x >= self.mip_width(lod) || y >= self.mip_height(lod) {
            return [0; 4];
        }
        let span = TILE >> lod.min(31);
        let (tx, ty) = (x / span, y / span);
        let Some(tile) = self.tile_lod(tx, ty, lod) else {
            return [0; 4];
        };
        let (tw, _) = self.tile_dims(tx, ty);
        let mip_tw = tw.div_ceil(1u32 << lod.min(31));
        let offset = ((y % span) as usize * mip_tw as usize + (x % span) as usize) * 4;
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
        self.read_row_into_lod(0, x, y, w, out);
    }

    /// Copy one row segment of one mip level into the start of `out`
    /// (`w * 4` bytes used). Blank tiles are skipped without a copy.
    pub fn read_row_into_lod(&self, lod: u32, x: u32, y: u32, w: u32, out: &mut [u8]) {
        let lod = lod.min(31);
        if y >= self.mip_height(lod) {
            out[..w as usize * 4].fill(0);
            return;
        }
        let span = TILE >> lod;
        let scale = 1u32 << lod;
        let width = self.mip_width(lod);
        let mut col = 0usize;
        while col < w as usize {
            let gx = x as usize + col;
            if gx >= width as usize {
                out[col * 4..w as usize * 4].fill(0);
                return;
            }
            let tx = gx as u32 / span;
            let local_x = gx as u32 % span;
            let (tw, _) = self.tile_dims(tx, y / span);
            let mip_tw = tw.div_ceil(scale) as usize;
            let run = (mip_tw - local_x as usize).min(w as usize - col);
            let at = col * 4..(col + run) * 4;
            match self.tile_lod(tx, y / span, lod) {
                Some(tile) => {
                    let src = ((y % span) as usize * mip_tw + local_x as usize) * 4;
                    out[at].copy_from_slice(&tile[src..src + run * 4]);
                }
                None => out[at].fill(0),
            }
            col += run;
        }
    }

    /// One clipped tile's LOD 0 bytes, zero-filled when the tile is blank.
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
                let region_row = |row: u32| {
                    let src = (row - y) as usize * w as usize * 4 + ((rx0 - x) as usize) * 4;
                    src..src + (rx1 - rx0) as usize * 4
                };
                // A write covering the whole clipped tile replaces it outright:
                // no old bytes are copied and no untouched rows are kept.
                if rx0 == tile_x && ry0 == tile_y && rx1 == tile_x + tw && ry1 == tile_y + th {
                    let mut bytes = Vec::with_capacity(tw as usize * th as usize * 4);
                    for row in ry0..ry1 {
                        bytes.extend_from_slice(&data[region_row(row)]);
                    }
                    self.set_tile(tx, ty, bytes);
                    continue;
                }
                let mut bytes = match self.tile(tx, ty) {
                    Some(tile) => tile.to_vec(),
                    None => vec![0u8; tw as usize * th as usize * 4],
                };
                for row in ry0..ry1 {
                    let tile_row = (row - tile_y) as usize;
                    let dst = tile_row * tw as usize * 4 + ((rx0 - tile_x) as usize) * 4;
                    let src = region_row(row);
                    bytes[dst..dst + src.len()].copy_from_slice(&data[src]);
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
                let mine = self.tile_block(tx, ty);
                let theirs = if same_shape {
                    other.tile_block(tx, ty)
                } else {
                    None
                };
                if same_shape && same_tile(mine, theirs) {
                    continue;
                }
                let (tw, th) = self.tile_dims(tx, ty);
                let data = match mine {
                    Some(tile) => tile.lod0().to_vec(),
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
            .map(|(_, tile)| tile.as_ref().map_or(0, |tile| tile.lod0().len() as u64))
            .sum()
    }
}
