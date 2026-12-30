//! The plain-data frame the application hands to the GPU compositor.
//!
//! The application owns the document; this crate owns no pixels. A
//! [`FrameSource`] exposes layer metadata and read-only tile bytes for one
//! frame, so the GPU path never aliases or mutates canonical state.

use crate::adjustment::BasicAdjustment;
use crate::blend::BlendMode;

/// Where the page sits inside the presented texture, in device pixels.
///
/// The texture is exactly the visible canvas area. A viewport pixel maps to a
/// document position through the page rectangle, which is what the shader
/// inverts per fragment.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Viewport {
    /// Presented texture size in device pixels.
    pub texture_width: u32,
    pub texture_height: u32,
    /// Document size in document pixels.
    pub document_width: u32,
    pub document_height: u32,
    /// Page origin inside the texture, in device pixels.
    pub page_x: f32,
    pub page_y: f32,
    /// Page size inside the texture, in device pixels.
    pub page_width: f32,
    pub page_height: f32,
}

impl Viewport {
    /// Device pixels per document pixel.
    pub fn scale(&self) -> f32 {
        if self.document_width == 0 {
            return 1.0;
        }
        self.page_width / self.document_width as f32
    }

    /// Document position of a texture pixel centre.
    pub fn texture_to_document(&self, x: f32, y: f32) -> (f32, f32) {
        if self.page_width <= 0.0 || self.page_height <= 0.0 {
            return (0.0, 0.0);
        }
        (
            (x - self.page_x) * self.document_width as f32 / self.page_width,
            (y - self.page_y) * self.document_height as f32 / self.page_height,
        )
    }

    /// Whether any page pixel is inside the texture.
    pub fn page_visible(&self) -> bool {
        self.page_width > 0.0
            && self.page_height > 0.0
            && self.page_x < self.texture_width as f32
            && self.page_y < self.texture_height as f32
            && self.page_x + self.page_width > 0.0
            && self.page_y + self.page_height > 0.0
    }
}

/// The live Crop preview's inverse mapping: the image pans and rotates under the frame.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CropPreview {
    /// Pan in document pixels (the logical screen offset divided by zoom).
    pub offset_x: f32,
    pub offset_y: f32,
    pub cos: f32,
    pub sin: f32,
    /// Frame centre in document pixels; used only when `has_pivot`.
    pub pivot_x: f32,
    pub pivot_y: f32,
    pub has_pivot: bool,
}

impl CropPreview {
    /// Map a document position through the preview's inverse transform.
    pub fn inverse(&self, x: f32, y: f32) -> (f32, f32) {
        if self.has_pivot {
            let dx = x - self.pivot_x - self.offset_x;
            let dy = y - self.pivot_y - self.offset_y;
            (
                self.pivot_x + dx * self.cos + dy * self.sin,
                self.pivot_y - dx * self.sin + dy * self.cos,
            )
        } else {
            (x - self.offset_x, y - self.offset_y)
        }
    }
}

/// A layer's placement, mirroring the compositor's transform fields.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LayerTransform {
    pub x: f32,
    pub y: f32,
    pub scale_x: f32,
    pub scale_y: f32,
    pub rotation_degrees: f32,
    pub flip_h: bool,
    pub flip_v: bool,
}

impl LayerTransform {
    pub const IDENTITY: LayerTransform = LayerTransform {
        x: 0.0,
        y: 0.0,
        scale_x: 1.0,
        scale_y: 1.0,
        rotation_degrees: 0.0,
        flip_h: false,
        flip_v: false,
    };

    /// Effective signed scale per axis (a flip negates it), as the compositor
    /// computes it.
    pub fn signed_scale(&self) -> (f64, f64) {
        (
            f64::from(self.scale_x) * if self.flip_h { -1.0 } else { 1.0 },
            f64::from(self.scale_y) * if self.flip_v { -1.0 } else { 1.0 },
        )
    }

    /// Rotation pivot in document space: the transformed layer centre.
    pub fn centre(&self, layer_width: u32, layer_height: u32) -> (f64, f64) {
        (
            f64::from(self.x) + f64::from(layer_width) * f64::from(self.scale_x).abs() / 2.0,
            f64::from(self.y) + f64::from(layer_height) * f64::from(self.scale_y).abs() / 2.0,
        )
    }
}

/// One layer's parameters for a frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LayerDesc {
    /// Stable layer identity; part of every pool key.
    pub uid: u64,
    pub width: u32,
    pub height: u32,
    /// Layer opacity as the compositor's `0..=255`.
    pub opacity: u8,
    pub blend: BlendMode,
    pub adjustment: BasicAdjustment,
    pub transform: LayerTransform,
}

/// One tile's straight-alpha RGBA8 bytes at one mip level.
#[derive(Clone, Copy, Debug)]
pub struct TileData<'a> {
    /// Identity of the owning tile block, for the pool key. A changed block
    /// pointer means changed bytes.
    pub block_id: u64,
    /// Clipped mip dimensions.
    pub width: u32,
    pub height: u32,
    pub pixels: &'a [u8],
}

/// Read-only access to one frame's layers and tiles.
///
/// Layer order is paint order: index 0 is the bottom layer. Tiles are indexed
/// by their LOD 0 grid coordinates at every LOD, matching the tile grid.
pub trait FrameSource {
    fn layer_count(&self) -> usize;
    fn layer(&self, index: usize) -> LayerDesc;
    /// The tile at `(tx, ty)` of `layer`, at mip `lod`, or `None` when blank.
    fn tile(&self, layer: usize, lod: u32, tx: u32, ty: u32) -> Option<TileData<'_>>;

    /// Identity of the tile's owning block at `(tx, ty)`, without reading mip
    /// pixels. Sources that can answer from their block index override this so
    /// a hash never forces mip generation.
    fn tile_block_id(&self, layer: usize, tx: u32, ty: u32) -> Option<u64> {
        self.tile(layer, 0, tx, ty).map(|tile| tile.block_id)
    }

    /// Whether this layer carries a live stroke whose tiles must upload atomically.
    fn layer_requires_complete_upload(&self, _layer: usize) -> bool {
        false
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// One tile of a test layer.
    #[derive(Clone)]
    pub struct TestTile {
        pub block_id: u64,
        pub width: u32,
        pub height: u32,
        pub pixels: Vec<u8>,
        /// Mip levels 1..=3, each with its clipped dimensions.
        pub mips: Vec<(u32, u32, Vec<u8>)>,
    }

    impl TestTile {
        fn new(block_id: u64, width: u32, height: u32, pixels: Vec<u8>) -> Self {
            let mips = build_mips(width, height, &pixels);
            Self {
                block_id,
                width,
                height,
                pixels,
                mips,
            }
        }

        fn lod(&self, lod: u32) -> Option<(u32, u32, &[u8])> {
            if lod == 0 {
                return Some((self.width, self.height, &self.pixels));
            }
            let (width, height, bytes) = self.mips.get(lod as usize - 1)?;
            Some((*width, *height, bytes))
        }
    }

    /// Box-halve straight-alpha bytes three times, mirroring the tile grid's
    /// mip shape.
    fn build_mips(width: u32, height: u32, pixels: &[u8]) -> Vec<(u32, u32, Vec<u8>)> {
        let mut mips = Vec::new();
        let (mut w, mut h) = (width, height);
        let mut source = pixels.to_vec();
        for _ in 0..3 {
            let (dw, dh) = (w.div_ceil(2), h.div_ceil(2));
            let mut target = vec![0u8; dw as usize * dh as usize * 4];
            for y in 0..dh {
                for x in 0..dw {
                    let mut sum = [0u32; 4];
                    let mut count = 0u32;
                    for dy in 0..2 {
                        for dx in 0..2 {
                            let (sx, sy) = (x * 2 + dx, y * 2 + dy);
                            if sx >= w || sy >= h {
                                continue;
                            }
                            let at = ((sy * w + sx) * 4) as usize;
                            for channel in 0..4 {
                                sum[channel] += u32::from(source[at + channel]);
                            }
                            count += 1;
                        }
                    }
                    let at = ((y * dw + x) * 4) as usize;
                    for channel in 0..4 {
                        target[at + channel] = (sum[channel] / count) as u8;
                    }
                }
            }
            mips.push((dw, dh, target.clone()));
            (w, h, source) = (dw, dh, target);
        }
        mips
    }

    /// One test layer: a grid of solid or patterned tiles.
    pub struct TestLayer {
        pub desc: LayerDesc,
        pub tiles: Vec<Option<TestTile>>,
    }

    /// A frame backed by owned test data.
    pub struct TestFrame {
        // Only the GPU differential tests read the viewport.
        #[cfg_attr(
            not(any(windows, target_os = "linux", target_os = "macos")),
            allow(dead_code)
        )]
        pub viewport: Viewport,
        pub layers: Vec<TestLayer>,
    }

    impl TestFrame {
        pub fn new(viewport: Viewport) -> Self {
            Self {
                viewport,
                layers: Vec::new(),
            }
        }

        pub fn push(&mut self, desc: LayerDesc, tiles_x: u32, tiles_y: u32) -> &mut TestLayer {
            let mut tiles = Vec::new();
            for ty in 0..tiles_y {
                for tx in 0..tiles_x {
                    let tw = desc.width.saturating_sub(tx * 256).min(256);
                    let th = desc.height.saturating_sub(ty * 256).min(256);
                    let mut pixels = vec![0u8; tw as usize * th as usize * 4];
                    for (index, px) in pixels.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                        let x = index as u32 % tw;
                        let y = index as u32 / tw;
                        *px = [(x % 256) as u8, (y % 256) as u8, ((x + y) % 256) as u8, 255];
                    }
                    tiles.push(Some(TestTile::new(
                        (ty * tiles_x + tx) as u64 + 1,
                        tw,
                        th,
                        pixels,
                    )));
                }
            }
            self.layers.push(TestLayer { desc, tiles });
            self.layers.last_mut().expect("just pushed")
        }
    }

    impl FrameSource for TestFrame {
        fn layer_count(&self) -> usize {
            self.layers.len()
        }

        fn layer(&self, index: usize) -> LayerDesc {
            self.layers[index].desc
        }

        fn tile(&self, layer: usize, lod: u32, tx: u32, ty: u32) -> Option<TileData<'_>> {
            let layer = &self.layers[layer];
            let tiles_x = layer.desc.width.div_ceil(256);
            let tile = layer.tiles.get((ty * tiles_x + tx) as usize)?.as_ref()?;
            let (width, height, pixels) = tile.lod(lod)?;
            Some(TileData {
                block_id: tile.block_id,
                width,
                height,
                pixels,
            })
        }
    }

    #[test]
    fn viewport_maps_texture_pixels_to_document_space() {
        let viewport = Viewport {
            texture_width: 100,
            texture_height: 50,
            document_width: 200,
            document_height: 100,
            page_x: 10.0,
            page_y: 5.0,
            page_width: 80.0,
            page_height: 40.0,
        };
        assert_eq!(viewport.scale(), 0.4);
        assert_eq!(viewport.texture_to_document(10.0, 5.0), (0.0, 0.0));
        assert_eq!(viewport.texture_to_document(90.0, 45.0), (200.0, 100.0));
        assert!(viewport.page_visible());
    }

    #[test]
    fn an_offscreen_page_is_not_visible() {
        let viewport = Viewport {
            texture_width: 100,
            texture_height: 50,
            document_width: 200,
            document_height: 100,
            page_x: -200.0,
            page_y: 0.0,
            page_width: 80.0,
            page_height: 40.0,
        };
        assert!(!viewport.page_visible());
    }

    #[test]
    fn centre_and_signed_scale_follow_the_compositor() {
        let transform = LayerTransform {
            x: 10.0,
            y: 20.0,
            scale_x: 2.0,
            scale_y: 0.5,
            rotation_degrees: 0.0,
            flip_h: true,
            flip_v: false,
        };
        assert_eq!(transform.signed_scale(), (-2.0, 0.5));
        assert_eq!(transform.centre(100, 40), (110.0, 30.0));
    }
}
