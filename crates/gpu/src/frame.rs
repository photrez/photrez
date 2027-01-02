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

/// One layer's optional grayscale mask parameters.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GpuLayerMask {
    pub enabled: bool,
    pub inverted: bool,
    pub default_value: u8,
    pub width: u32,
    pub height: u32,
    pub transform: LayerTransform,
    /// True when the sparse mask grid has no allocated tiles and evaluates uniformly.
    pub is_uniform: bool,
}

impl GpuLayerMask {
    /// Effective 0..=255 scalar outside mask bounds and for uniform masks.
    pub fn effective_default(self) -> u8 {
        if self.inverted {
            255 - self.default_value
        } else {
            self.default_value
        }
    }

    /// True when the active mask uniformly hides every pixel.
    pub fn is_fully_hidden(self) -> bool {
        self.enabled && self.is_uniform && self.effective_default() == 0
    }

    /// True when the mask leaves every pixel unchanged.
    pub fn is_identity(self) -> bool {
        !self.enabled || (self.is_uniform && self.effective_default() == 255)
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
    pub visible: bool,
    pub mask: Option<GpuLayerMask>,
    pub clipping_mask: bool,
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

/// One sparse grayscale mask tile (up to 256x256, 1 byte per pixel).
#[derive(Clone, Copy, Debug)]
pub struct MaskTileData<'a> {
    pub block_id: u64,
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

    /// Sparse 256x256 grayscale mask tile at `(tx, ty)`, or `None` when default/uniform.
    fn mask_tile(&self, _layer: usize, _tx: u32, _ty: u32) -> Option<MaskTileData<'_>> {
        None
    }

    /// Stable block identity of the sparse mask tile at `(tx, ty)`.
    fn mask_tile_block_id(&self, layer: usize, tx: u32, ty: u32) -> Option<u64> {
        self.mask_tile(layer, tx, ty).map(|tile| tile.block_id)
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

    /// One sparse grayscale mask tile of a test layer.
    #[derive(Clone)]
    pub struct TestMaskTile {
        pub block_id: u64,
        pub width: u32,
        pub height: u32,
        pub pixels: Vec<u8>,
    }

    /// One test layer: a grid of solid or patterned tiles plus optional sparse mask tiles.
    pub struct TestLayer {
        pub desc: LayerDesc,
        pub tiles: Vec<Option<TestTile>>,
        pub mask_tiles: Vec<Option<TestMaskTile>>,
    }

    impl TestLayer {
        #[cfg_attr(
            not(any(windows, target_os = "linux", target_os = "macos")),
            allow(dead_code)
        )]
        pub fn set_mask_row_major(
            &mut self,
            mask: GpuLayerMask,
            row_major: &[u8],
            block_base: u64,
        ) {
            let tiles_x = mask.width.div_ceil(256);
            let tiles_y = mask.height.div_ceil(256);
            let mut tiles = Vec::with_capacity((tiles_x * tiles_y) as usize);
            let mut any_non_default = false;
            for ty in 0..tiles_y {
                for tx in 0..tiles_x {
                    let tw = mask.width.saturating_sub(tx * 256).min(256);
                    let th = mask.height.saturating_sub(ty * 256).min(256);
                    let mut pixels = Vec::with_capacity((tw * th) as usize);
                    for row in 0..th {
                        let start = ((ty * 256 + row) * mask.width + tx * 256) as usize;
                        pixels.extend_from_slice(&row_major[start..start + tw as usize]);
                    }
                    if pixels.iter().all(|&byte| byte == mask.default_value) {
                        tiles.push(None);
                    } else {
                        any_non_default = true;
                        tiles.push(Some(TestMaskTile {
                            block_id: block_base + u64::from(ty * tiles_x + tx) + 1,
                            width: tw,
                            height: th,
                            pixels,
                        }));
                    }
                }
            }
            let mut final_mask = mask;
            final_mask.is_uniform = !any_non_default;
            self.desc.mask = Some(final_mask);
            self.mask_tiles = tiles;
        }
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
            self.layers.push(TestLayer {
                desc,
                tiles,
                mask_tiles: Vec::new(),
            });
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

        fn mask_tile(&self, layer: usize, tx: u32, ty: u32) -> Option<MaskTileData<'_>> {
            let layer = &self.layers[layer];
            let mask = layer.desc.mask?;
            let tiles_x = mask.width.div_ceil(256);
            let tile = layer
                .mask_tiles
                .get((ty * tiles_x + tx) as usize)?
                .as_ref()?;
            Some(MaskTileData {
                block_id: tile.block_id,
                width: tile.width,
                height: tile.height,
                pixels: &tile.pixels,
            })
        }
    }

    fn parity_viewport() -> Viewport {
        Viewport {
            texture_width: 384,
            texture_height: 320,
            document_width: 300,
            document_height: 260,
            page_x: 0.0,
            page_y: 0.0,
            page_width: 384.0,
            page_height: 320.0,
        }
    }

    #[cfg_attr(
        not(any(windows, target_os = "linux", target_os = "macos")),
        allow(dead_code)
    )]
    pub fn test_layer_desc(
        uid: u64,
        width: u32,
        height: u32,
        blend: BlendMode,
        opacity: u8,
    ) -> LayerDesc {
        LayerDesc {
            uid,
            width,
            height,
            opacity,
            blend,
            adjustment: BasicAdjustment::NONE,
            transform: LayerTransform::IDENTITY,
            visible: true,
            mask: None,
            clipping_mask: false,
        }
    }

    fn tint_layer_tiles(layer: &mut TestLayer, r_bias: u8, g_bias: u8, b_bias: u8, alpha: u8) {
        let tint = |bytes: &mut [u8]| {
            for px in bytes.as_chunks_mut::<4>().0 {
                px[0] = px[0].wrapping_add(r_bias);
                px[1] = px[1].wrapping_add(g_bias);
                px[2] = px[2].wrapping_add(b_bias);
                px[3] = alpha;
            }
        };
        for tile in layer.tiles.iter_mut().flatten() {
            tint(&mut tile.pixels);
            for (_, _, mip) in &mut tile.mips {
                tint(mip);
            }
        }
    }

    #[cfg_attr(
        not(any(windows, target_os = "linux", target_os = "macos")),
        allow(dead_code)
    )]
    pub fn uniform_mask_frame(default_value: u8, inverted: bool, enabled: bool) -> TestFrame {
        let mut frame = TestFrame::new(parity_viewport());
        frame.push(test_layer_desc(101, 300, 260, BlendMode::Normal, 255), 2, 2);
        let top = frame.push(test_layer_desc(102, 300, 260, BlendMode::Normal, 210), 2, 2);
        tint_layer_tiles(top, 120, 40, 200, 255);
        top.desc.mask = Some(GpuLayerMask {
            enabled,
            inverted,
            default_value,
            width: 300,
            height: 260,
            transform: LayerTransform::IDENTITY,
            is_uniform: true,
        });
        frame
    }

    #[cfg_attr(
        not(any(windows, target_os = "linux", target_os = "macos")),
        allow(dead_code)
    )]
    pub fn multi_tile_painted_mask_frame(
        default_value: u8,
        inverted: bool,
        mask_transform: LayerTransform,
        layer_transform: LayerTransform,
        block_base: u64,
    ) -> TestFrame {
        let mut frame = TestFrame::new(parity_viewport());
        frame.push(test_layer_desc(201, 300, 260, BlendMode::Normal, 255), 2, 2);
        let top = frame.push(test_layer_desc(202, 300, 260, BlendMode::Normal, 230), 2, 2);
        tint_layer_tiles(top, 90, 170, 50, 240);
        top.desc.transform = layer_transform;
        let (mw, mh) = (280u32, 270u32);
        let mut mask_bytes = vec![default_value; (mw * mh) as usize];
        for y in 0..mh {
            for x in 0..mw {
                // Span across both x=256 and y=256 tile seams with smooth gradients and sharp edges.
                let val = if x < 24 && y < 24 {
                    0
                } else if x >= 244 && y >= 244 {
                    ((x - 244) * 7 + (y - 244) * 9).min(255) as u8
                } else {
                    ((x * 3 + y * 5) % 256) as u8
                };
                mask_bytes[(y * mw + x) as usize] = val;
            }
        }
        top.set_mask_row_major(
            GpuLayerMask {
                enabled: true,
                inverted,
                default_value,
                width: mw,
                height: mh,
                transform: mask_transform,
                is_uniform: false,
            },
            &mask_bytes,
            block_base,
        );
        frame
    }

    #[cfg_attr(
        not(any(windows, target_os = "linux", target_os = "macos")),
        allow(dead_code)
    )]
    pub fn clipping_run_frame(blend_a: BlendMode, blend_b: BlendMode) -> TestFrame {
        let mut frame = TestFrame::new(parity_viewport());
        // Layer 0: opaque backdrop so reading destination alpha instead of base alpha would fail.
        let bg = frame.push(test_layer_desc(301, 300, 260, BlendMode::Normal, 255), 2, 2);
        tint_layer_tiles(bg, 30, 80, 140, 255);

        // Layer 1: translucent offset base layer with a painted mask.
        let base = frame.push(test_layer_desc(302, 180, 160, BlendMode::Normal, 190), 1, 1);
        tint_layer_tiles(base, 200, 50, 30, 220);
        base.desc.transform = LayerTransform {
            x: 45.0,
            y: 35.0,
            scale_x: 1.0,
            scale_y: 1.0,
            rotation_degrees: 12.0,
            flip_h: false,
            flip_v: false,
        };
        let mut base_mask = vec![255u8; 180 * 160];
        for y in 0..160u32 {
            for x in 0..180u32 {
                base_mask[(y * 180 + x) as usize] = if x < 40 {
                    0
                } else if x < 120 {
                    ((x - 40) * 3).min(255) as u8
                } else {
                    255
                };
            }
        }
        base.set_mask_row_major(
            GpuLayerMask {
                enabled: true,
                inverted: false,
                default_value: 255,
                width: 180,
                height: 160,
                transform: base.desc.transform,
                is_uniform: false,
            },
            &base_mask,
            30_000,
        );

        // Layer 2: clipped child 1 with non-Normal blend mode.
        let child_a = frame.push(test_layer_desc(303, 300, 260, blend_a, 220), 2, 2);
        tint_layer_tiles(child_a, 40, 210, 90, 240);
        child_a.desc.clipping_mask = true;

        // Layer 3: clipped child 2 with non-Normal blend mode and adjustment.
        let child_b = frame.push(test_layer_desc(304, 300, 260, blend_b, 175), 2, 2);
        tint_layer_tiles(child_b, 220, 140, 40, 255);
        child_b.desc.clipping_mask = true;
        child_b.desc.adjustment = BasicAdjustment {
            brightness: 15.0,
            contrast: 20.0,
            saturation: -10.0,
        };

        // Layer 4: unclipped top layer outside the clipping run.
        let top = frame.push(test_layer_desc(305, 90, 80, BlendMode::Normal, 160), 1, 1);
        tint_layer_tiles(top, 180, 30, 220, 255);
        top.desc.transform.x = 180.0;
        top.desc.transform.y = 140.0;

        frame
    }

    #[cfg_attr(
        not(any(windows, target_os = "linux", target_os = "macos")),
        allow(dead_code)
    )]
    pub fn hidden_base_and_orphan_clipping_frame() -> TestFrame {
        let mut frame = TestFrame::new(parity_viewport());
        // Layer 0: orphan clipped layer at bottom renders unclipped.
        let orphan = frame.push(test_layer_desc(401, 140, 120, BlendMode::Normal, 255), 1, 1);
        tint_layer_tiles(orphan, 190, 60, 40, 255);
        orphan.desc.clipping_mask = true;

        // Layer 1: hidden base layer hides its clipped child.
        let hidden_base = frame.push(test_layer_desc(402, 200, 200, BlendMode::Normal, 255), 1, 1);
        hidden_base.desc.visible = false;
        let hidden_child = frame.push(test_layer_desc(403, 300, 260, BlendMode::Normal, 255), 2, 2);
        tint_layer_tiles(hidden_child, 255, 255, 0, 255);
        hidden_child.desc.clipping_mask = true;

        // Layer 3: visible base + clipped child.
        let visible_base = frame.push(test_layer_desc(404, 100, 100, BlendMode::Normal, 210), 1, 1);
        tint_layer_tiles(visible_base, 30, 140, 220, 255);
        visible_base.desc.transform.x = 150.0;
        visible_base.desc.transform.y = 110.0;
        let visible_child = frame.push(
            test_layer_desc(405, 300, 260, BlendMode::Overlay, 200),
            2,
            2,
        );
        tint_layer_tiles(visible_child, 230, 190, 60, 255);
        visible_child.desc.clipping_mask = true;

        frame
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
