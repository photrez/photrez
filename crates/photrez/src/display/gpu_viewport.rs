//! Opt-in GPU viewport seam.
//!
//! When `PHOTREZ_GPU_VIEWPORT=1` and the window's Direct3D 11 device is
//! available, the canvas composites on the GPU and paints one external
//! texture. Any refusal or failure keeps the CPU canvas path, so the document
//! is never produced only by the GPU.
//!
//! The frame given to the GPU owns `Arc` clones of the layers' immutable state
//! nodes, so it reads canonical tiles without aliasing the mutable document.

use std::sync::Arc;

#[cfg(windows)]
use gpui_kit::size;
use gpui_kit::{Bounds, DevicePixels, Pixels, Size, Window};
use photrez_core::document::content::{
    BlendMode as CoreBlendMode, DocumentView, LayerType, Transform2D,
};
use photrez_core::pixel::Document;
use photrez_core::raster::state_node::StateNode;
use photrez_gpu::{
    BasicAdjustment, BlendMode, FrameSource, LayerDesc, LayerTransform, TileData, Viewport,
};

#[cfg(windows)]
use gpui_kit::GpuHandle;
#[cfg(windows)]
use photrez_gpu::GpuBackend;

/// One composed viewport texture handed to the paint pass.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) struct GpuPresent {
    #[cfg(windows)]
    view: photrez_gpu::native::ID3D11ShaderResourceView,
    size: Size<DevicePixels>,
    generation: u64,
}

impl GpuPresent {
    /// Paint the texture over the canvas element. The platform skips it
    /// cleanly when the device generation moved since it was composed.
    pub(crate) fn paint(&self, window: &mut Window, bounds: Bounds<Pixels>) {
        #[cfg(windows)]
        {
            // A resize between compose and paint leaves the texture sized for
            // the old bounds; ask for the frame that recomposes it.
            let scale = window.scale_factor();
            let current = size(
                DevicePixels((f32::from(bounds.size.width) * scale).round().max(1.0) as i32),
                DevicePixels((f32::from(bounds.size.height) * scale).round().max(1.0) as i32),
            );
            if current != self.size {
                window.request_animation_frame();
            }
            window.paint_external_texture(
                bounds,
                self.size,
                GpuHandle::new(self.view.clone()),
                self.generation,
            );
        }
        #[cfg(not(windows))]
        let _ = (window, bounds);
    }
}

/// GPU viewport state for one window.
pub(crate) struct GpuViewport {
    enabled: bool,
    #[cfg(windows)]
    backend: Option<GpuBackend>,
    failed: bool,
    last_frame_ok: bool,
    uploads_deferred: bool,
    #[cfg(windows)]
    generation: Option<u64>,
}

impl GpuViewport {
    pub(crate) fn new() -> Self {
        let enabled = photrez_gpu::viewport_enabled();
        if enabled {
            photrez_gpu::prewarm_shader_cache();
        }
        Self {
            enabled,
            #[cfg(windows)]
            backend: None,
            failed: false,
            last_frame_ok: false,
            uploads_deferred: false,
            #[cfg(windows)]
            generation: None,
        }
    }

    /// Whether the GPU path is active and its last frame composed. The CPU
    /// canvas may stay stale only while this is true.
    pub(crate) fn healthy(&self) -> bool {
        self.enabled && !self.failed && self.last_frame_ok
    }

    /// Whether the opt-in flag enabled the GPU path for this window.
    pub(crate) fn enabled(&self) -> bool {
        self.enabled
    }

    /// Whether the last frame skipped an upload for its time budget.
    pub(crate) fn uploads_deferred(&self) -> bool {
        self.uploads_deferred
    }

    /// Withdraw the last frame's success without disabling the path: the CPU
    /// takes over until a later frame composes.
    pub(crate) fn refuse(&mut self) {
        self.last_frame_ok = false;
    }

    /// Compose the frame, or refuse it and leave the CPU path in charge.
    #[cfg(windows)]
    pub(crate) fn present(
        &mut self,
        window: &Window,
        frame: Option<&GpuDocumentFrame>,
        viewport: Viewport,
        active_layer: Option<usize>,
    ) -> Option<GpuPresent> {
        self.last_frame_ok = false;
        self.uploads_deferred = false;
        if !self.enabled || self.failed {
            return None;
        }
        let frame = frame?;
        let device = window.gpu_device()?;
        if self.generation != Some(device.generation) {
            // A new device set invalidates every resource made on the old one.
            self.backend = None;
            self.generation = Some(device.generation);
        }
        if self.backend.is_none() {
            let native = device
                .native
                .downcast_ref::<photrez_gpu::native::ID3D11Device>()?;
            match GpuBackend::new(native, device.generation) {
                Ok(backend) => self.backend = Some(backend),
                Err(_) => {
                    self.failed = true;
                    return None;
                }
            }
        }
        let backend = self.backend.as_mut()?;
        match backend.compose(frame, viewport, active_layer) {
            Ok(presented) => {
                self.last_frame_ok = true;
                self.uploads_deferred = backend.stats().uploads_deferred;
                Some(GpuPresent {
                    view: presented.view().clone(),
                    size: size(
                        DevicePixels(presented.width() as i32),
                        DevicePixels(presented.height() as i32),
                    ),
                    generation: presented.generation(),
                })
            }
            Err(_) => {
                self.failed = true;
                self.backend = None;
                None
            }
        }
    }

    /// The GPU viewport is Windows-only until the other backends land.
    #[cfg(not(windows))]
    pub(crate) fn present(
        &mut self,
        _window: &Window,
        _frame: Option<&GpuDocumentFrame>,
        _viewport: Viewport,
        _active_layer: Option<usize>,
    ) -> Option<GpuPresent> {
        self.last_frame_ok = false;
        self.uploads_deferred = false;
        None
    }
}

/// One layer of an owned frame: metadata plus the immutable tile state.
struct GpuLayer {
    desc: LayerDesc,
    state: Arc<StateNode>,
}

/// A frame that owns everything it reads, so it outlives the document borrow.
pub(crate) struct GpuDocumentFrame {
    layers: Vec<GpuLayer>,
}

impl GpuDocumentFrame {
    /// Build a frame when every visible layer is a raster layer. Shape and
    /// text layers keep the CPU path, whose rasterized tiles stay cached.
    pub(crate) fn new(content: &DocumentView<'_>, document: &Document) -> Option<Self> {
        let mut layers = Vec::with_capacity(content.layers.len());
        // Content lists layers top first; the compositor paints bottom first.
        for layer in content.layers.iter().rev() {
            if !layer.visible {
                continue;
            }
            if layer.layer_type != LayerType::Raster {
                return None;
            }
            let canonical = document.get_layer(&layer.id)?;
            layers.push(GpuLayer {
                desc: LayerDesc {
                    uid: layer_uid(&layer.id),
                    width: canonical.width,
                    height: canonical.height,
                    opacity: (layer.opacity.clamp(0.0, 1.0) * 255.0).round() as u8,
                    blend: blend_mode(&layer.blend_mode),
                    adjustment: adjustment(layer.basic_adjustment.as_ref()),
                    transform: layer_transform(&layer.transform),
                },
                state: canonical.current_state(),
            });
        }
        Some(Self { layers })
    }

    /// Index of a layer id in paint order, when it is on the GPU path.
    pub(crate) fn index_of(&self, id: Option<&str>) -> Option<usize> {
        let id = id?;
        let uid = layer_uid(id);
        self.layers.iter().position(|layer| layer.desc.uid == uid)
    }

    /// Preview one adjustment channel without touching the document.
    pub(crate) fn override_adjustment(&mut self, layer: usize, channel: u8, value: f32) {
        let Some(layer) = self.layers.get_mut(layer) else {
            return;
        };
        match channel {
            0 => layer.desc.adjustment.brightness = value,
            1 => layer.desc.adjustment.contrast = value,
            _ => layer.desc.adjustment.saturation = value,
        }
    }

    /// Preview one opacity without touching the document.
    pub(crate) fn override_opacity(&mut self, layer: usize, value: f32) {
        if let Some(layer) = self.layers.get_mut(layer) {
            layer.desc.opacity = (value.clamp(0.0, 1.0) * 255.0).round() as u8;
        }
    }

    /// Preview a transform drag without touching the document.
    pub(crate) fn override_transform(&mut self, layer: usize, transform: &Transform2D) {
        if let Some(layer) = self.layers.get_mut(layer) {
            layer.desc.transform = layer_transform(transform);
        }
    }
}

impl FrameSource for GpuDocumentFrame {
    fn layer_count(&self) -> usize {
        self.layers.len()
    }

    fn layer(&self, index: usize) -> LayerDesc {
        self.layers[index].desc
    }

    fn tile(&self, layer: usize, lod: u32, tx: u32, ty: u32) -> Option<TileData<'_>> {
        let state = &self.layers[layer].state;
        let block = state.grid.tile_block(tx, ty)?;
        let (width, height) = block.mip_dims(lod);
        Some(TileData {
            block_id: block.id(),
            width,
            height,
            pixels: block.mip(lod)?,
        })
    }

    fn tile_block_id(&self, layer: usize, tx: u32, ty: u32) -> Option<u64> {
        let state = &self.layers.get(layer)?.state;
        Some(state.grid.tile_block(tx, ty)?.id())
    }
}

/// Viewport for a canvas element: the page rectangle in device pixels.
pub(crate) fn viewport(
    bounds: Bounds<Pixels>,
    scale_factor: f32,
    document: (u32, u32),
    page: (f32, f32, f32, f32),
) -> Viewport {
    let (page_x, page_y, page_w, page_h) = page;
    Viewport {
        texture_width: device_edge(bounds.size.width, scale_factor),
        texture_height: device_edge(bounds.size.height, scale_factor),
        document_width: document.0,
        document_height: document.1,
        page_x: page_x * scale_factor,
        page_y: page_y * scale_factor,
        page_width: page_w * scale_factor,
        page_height: page_h * scale_factor,
    }
}

fn device_edge(value: Pixels, scale_factor: f32) -> u32 {
    (f32::from(value) * scale_factor).round().max(1.0) as u32
}

fn layer_uid(id: &str) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in id.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

fn blend_mode(mode: &CoreBlendMode) -> BlendMode {
    match mode {
        CoreBlendMode::Normal => BlendMode::Normal,
        CoreBlendMode::Multiply => BlendMode::Multiply,
        CoreBlendMode::Screen => BlendMode::Screen,
        CoreBlendMode::Overlay => BlendMode::Overlay,
        CoreBlendMode::Darken => BlendMode::Darken,
        CoreBlendMode::Lighten => BlendMode::Lighten,
        CoreBlendMode::ColorDodge => BlendMode::ColorDodge,
        CoreBlendMode::ColorBurn => BlendMode::ColorBurn,
        CoreBlendMode::SoftLight => BlendMode::SoftLight,
        CoreBlendMode::HardLight => BlendMode::HardLight,
        CoreBlendMode::Difference => BlendMode::Difference,
        CoreBlendMode::Exclusion => BlendMode::Exclusion,
    }
}

fn adjustment(
    adjustment: Option<&photrez_core::document::content::BasicAdjustment>,
) -> BasicAdjustment {
    match adjustment {
        Some(adjustment) => BasicAdjustment {
            brightness: adjustment.brightness as f32,
            contrast: adjustment.contrast as f32,
            saturation: adjustment.saturation as f32,
        },
        None => BasicAdjustment::NONE,
    }
}

fn layer_transform(transform: &Transform2D) -> LayerTransform {
    LayerTransform {
        x: transform.x as f32,
        y: transform.y as f32,
        scale_x: transform.scale_x as f32,
        scale_y: transform.scale_y as f32,
        rotation_degrees: transform.rotation as f32,
        flip_h: transform.flip_h,
        flip_v: transform.flip_v,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{point, px};
    use photrez_core::document::content::PtzLayer;

    fn raster_layer(id: &str) -> PtzLayer {
        PtzLayer {
            id: id.to_owned(),
            name: id.to_owned(),
            layer_type: LayerType::Raster,
            visible: true,
            opacity: 1.0,
            locked: false,
            is_background: None,
            lock_transparency: None,
            lock_position: None,
            lock_rotation: None,
            has_adjustments: None,
            basic_adjustment: None,
            resource_id: None,
            blend_mode: CoreBlendMode::Normal,
            transform: Transform2D {
                x: 0.0,
                y: 0.0,
                scale_x: 1.0,
                scale_y: 1.0,
                rotation: 0.0,
                flip_h: false,
                flip_v: false,
            },
            width: 4.0,
            height: 4.0,
            shape_params: None,
            text_data: None,
        }
    }

    #[test]
    fn the_bottom_layer_is_index_zero() {
        let layers: Vec<Arc<PtzLayer>> = ["top", "middle", "bottom"]
            .into_iter()
            .map(|id| Arc::new(raster_layer(id)))
            .collect();
        let view = DocumentView {
            id: "doc",
            name: "Doc",
            width: 4.0,
            height: 4.0,
            layers: &layers,
            selection: None,
        };
        let mut document = Document::new();
        for id in ["top", "middle", "bottom"] {
            document
                .resize_layer(id, 4, 4, vec![0; 4 * 4 * 4])
                .expect("layer");
        }
        let frame = GpuDocumentFrame::new(&view, &document).expect("frame");
        let order: Vec<u64> = frame.layers.iter().map(|layer| layer.desc.uid).collect();
        assert_eq!(
            order,
            [layer_uid("bottom"), layer_uid("middle"), layer_uid("top")]
        );
    }

    #[test]
    fn a_refused_frame_withdraws_health_but_keeps_the_opt_in() {
        let mut viewport = GpuViewport::new();
        viewport.enabled = true;
        viewport.failed = false;
        viewport.last_frame_ok = true;
        viewport.refuse();
        assert!(!viewport.healthy());
        assert!(viewport.enabled(), "a refusal is not a permanent failure");
    }

    #[test]
    fn a_replaced_block_gets_a_fresh_identity() {
        let layers = [Arc::new(raster_layer("only"))];
        let view = DocumentView {
            id: "doc",
            name: "Doc",
            width: 4.0,
            height: 4.0,
            layers: &layers,
            selection: None,
        };
        let mut document = Document::new();
        document
            .resize_layer("only", 4, 4, vec![3; 4 * 4 * 4])
            .expect("layer");
        let first = GpuDocumentFrame::new(&view, &document)
            .expect("frame")
            .tile_block_id(0, 0, 0);
        document
            .resize_layer("only", 4, 4, vec![7; 4 * 4 * 4])
            .expect("layer");
        let second = GpuDocumentFrame::new(&view, &document)
            .expect("frame")
            .tile_block_id(0, 0, 0);
        assert!(first.is_some());
        assert_ne!(first, second, "a replaced block is not the same tile");
    }

    #[test]
    fn layer_ids_hash_stably_and_distinctly() {
        assert_eq!(layer_uid("layer-a"), layer_uid("layer-a"));
        assert_ne!(layer_uid("layer-a"), layer_uid("layer-b"));
    }

    #[test]
    fn every_document_blend_mode_maps_to_a_distinct_gpu_mode() {
        use photrez_core::document::content::BlendMode as Core;
        let core = [
            Core::Normal,
            Core::Multiply,
            Core::Screen,
            Core::Overlay,
            Core::Darken,
            Core::Lighten,
            Core::ColorDodge,
            Core::ColorBurn,
            Core::SoftLight,
            Core::HardLight,
            Core::Difference,
            Core::Exclusion,
        ];
        let mut seen = std::collections::HashSet::new();
        for mode in core {
            assert!(seen.insert(blend_mode(&mode).index()), "{mode:?} is unique");
        }
        assert_eq!(seen.len(), 12);
    }

    #[test]
    fn the_viewport_page_is_scaled_to_device_pixels() {
        let bounds = Bounds {
            origin: point(px(0.), px(0.)),
            size: gpui_kit::size(px(200.), px(100.)),
        };
        let viewport = viewport(bounds, 2.0, (300, 260), (10.0, 20.0, 50.0, 40.0));
        assert_eq!(
            (viewport.texture_width, viewport.texture_height),
            (400, 200)
        );
        assert_eq!((viewport.page_x, viewport.page_y), (20.0, 40.0));
        assert_eq!((viewport.page_width, viewport.page_height), (100.0, 80.0));
        assert_eq!(viewport.scale(), 100.0 / 300.0);
    }
}
