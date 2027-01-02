//! GPU viewport seam.
//!
//! When the resolved renderer is Auto (the Windows default) and the window's
//! Direct3D 11 device is available, the canvas composites on the GPU and
//! paints one external texture. Any refusal or failure keeps the CPU canvas
//! path, so the document is never produced only by the GPU.
//!
//! The frame given to the GPU owns `Arc` clones of the layers' immutable state
//! nodes, so it reads canonical tiles without aliasing the mutable document.

use std::sync::Arc;
#[cfg(target_os = "linux")]
use std::sync::Weak;

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
use gpui_kit::size;
use gpui_kit::{Bounds, DevicePixels, Pixels, Size, Window};
use photrez_core::document::content::{
    BlendMode as CoreBlendMode, DocumentView, LayerMaskMeta, LayerType, Transform2D,
};
use photrez_core::document::layer_params::TextData;
use photrez_core::pixel::Document;
use photrez_core::raster::mask::MaskStateNode;
use photrez_core::raster::state_node::{StateNode, TileGrid};
use photrez_gpu::frame::CropPreview;
use photrez_gpu::{
    BasicAdjustment, BlendMode, FrameSource, GpuLayerMask, LayerDesc, LayerTransform, MaskTileData,
    TileData, Viewport, ViewportMode,
};

use crate::services::gpu_sentinel::GpuSentinel;

#[cfg(any(windows, target_os = "macos"))]
use gpui_kit::{DynamicTexture, GpuHandle};
#[cfg(target_os = "linux")]
use gpui_renderer_wgpu::{WgpuContext, WgpuDynamicTexture, wgpu_context};
#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
use photrez_gpu::GpuBackend;

/// One composed viewport texture handed to the paint pass.
#[derive(Clone)]
#[cfg_attr(
    not(any(windows, target_os = "linux", target_os = "macos")),
    allow(dead_code)
)]
pub(crate) struct GpuPresent {
    #[cfg(any(windows, target_os = "macos"))]
    texture: DynamicTexture,
    #[cfg(target_os = "linux")]
    texture: Weak<WgpuDynamicTexture>,
    size: Size<DevicePixels>,
}

impl GpuPresent {
    /// Paint the texture over the canvas element. The platform skips it
    /// cleanly when the device generation moved since it was composed.
    pub(crate) fn paint(&self, window: &mut Window, bounds: Bounds<Pixels>) {
        #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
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
            #[cfg(any(windows, target_os = "macos"))]
            let _ = window.paint_dynamic_texture(bounds, self.texture);
            #[cfg(target_os = "linux")]
            if let Some(texture) = self.texture.upgrade() {
                let _ = texture.paint(window, bounds);
            }
        }
        #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
        let _ = (window, bounds);
    }
}

/// GPU viewport state for one window.
pub(crate) struct GpuViewport {
    enabled: bool,
    sentinel: GpuSentinel,
    #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
    backend: Option<GpuBackend>,
    #[cfg(any(windows, target_os = "macos"))]
    dynamic_texture: Option<DynamicTexture>,
    #[cfg(target_os = "linux")]
    dynamic_texture: Option<(Size<DevicePixels>, Arc<WgpuDynamicTexture>)>,
    failed: bool,
    last_frame_ok: bool,
    #[cfg(test)]
    forced_healthy: bool,
    uploads_deferred: bool,
    #[cfg(any(windows, target_os = "macos"))]
    generation: Option<u64>,
    #[cfg(target_os = "linux")]
    wgpu_device: Option<Arc<photrez_gpu::native::wgpu::Device>>,
    #[cfg(target_os = "linux")]
    wgpu_generation: u64,
    /// The document the backend's resident fallbacks belong to.
    #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
    document_id: Option<String>,
    shape_text: ShapeTextCache,
}

impl Drop for GpuViewport {
    fn drop(&mut self) {
        self.sentinel.disarm();
        #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
        self.release_dynamic_texture();
    }
}

impl GpuViewport {
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn new(mode: ViewportMode) -> Self {
        Self::with_sentinel(mode, GpuSentinel::disabled())
    }

    pub(crate) fn with_sentinel(mode: ViewportMode, sentinel: GpuSentinel) -> Self {
        let mut viewport = Self {
            enabled: false,
            sentinel,
            #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
            backend: None,
            #[cfg(any(windows, target_os = "macos"))]
            dynamic_texture: None,
            #[cfg(target_os = "linux")]
            dynamic_texture: None,
            failed: false,
            last_frame_ok: false,
            #[cfg(test)]
            forced_healthy: false,
            uploads_deferred: false,
            #[cfg(any(windows, target_os = "macos"))]
            generation: None,
            #[cfg(target_os = "linux")]
            wgpu_device: None,
            #[cfg(target_os = "linux")]
            wgpu_generation: 0,
            #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
            document_id: None,
            shape_text: ShapeTextCache::new(),
        };
        viewport.apply_mode(mode, false);
        viewport
    }

    #[cfg(any(windows, target_os = "macos"))]
    fn release_dynamic_texture(&mut self) {
        if let Some(texture) = self.dynamic_texture.take() {
            texture.remove();
        }
    }

    #[cfg(target_os = "linux")]
    fn release_dynamic_texture(&mut self) {
        self.dynamic_texture = None;
    }

    /// Switch renderer live from Settings. Auto enables the path and warms the
    /// shader cache; CPU drops the GPU health and backend so the next frame
    /// paints the CPU canvas.
    pub(crate) fn set_mode(&mut self, mode: ViewportMode) {
        self.apply_mode(mode, true);
    }

    fn apply_mode(&mut self, mode: ViewportMode, manual_switch: bool) {
        let enabled = mode.enabled() && photrez_gpu::PLATFORM_SUPPORTS_GPU_BACKEND;
        self.enabled = enabled;
        self.failed = false;
        self.last_frame_ok = false;
        self.uploads_deferred = false;
        if enabled {
            if manual_switch {
                self.sentinel.reset_for_manual_retry();
            }
        } else {
            self.sentinel.disarm();
        }
        #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
        {
            self.backend = None;
            self.release_dynamic_texture();
        }
        if enabled {
            photrez_gpu::prewarm_shader_cache();
        }
    }

    /// Whether the opt-in GPU path is configured for this window.
    pub(crate) fn enabled(&self) -> bool {
        self.enabled
    }

    /// Build the frame this viewport would compose, reusing cached shape and
    /// text bitmaps.
    pub(crate) fn frame(
        &mut self,
        content: &DocumentView<'_>,
        document: &Document,
    ) -> Option<GpuDocumentFrame> {
        GpuDocumentFrame::new(content, document, &mut self.shape_text)
    }

    /// Build the frame with a live text draft in place of one layer's committed text.
    pub(crate) fn frame_with_text_draft(
        &mut self,
        content: &DocumentView<'_>,
        document: &Document,
        layer_id: &str,
        draft: &TextData,
    ) -> Option<GpuDocumentFrame> {
        GpuDocumentFrame::with_text_draft(
            content,
            document,
            &mut self.shape_text,
            (layer_id, draft),
        )
    }

    /// Build the frame with a live shape draft in place of one layer's committed shape.
    pub(crate) fn frame_with_shape_draft(
        &mut self,
        content: &DocumentView<'_>,
        document: &Document,
        layer_id: &str,
        draft: &photrez_core::document::layer_params::ShapeParams,
    ) -> Option<GpuDocumentFrame> {
        GpuDocumentFrame::with_shape_draft(
            content,
            document,
            &mut self.shape_text,
            (layer_id, draft),
        )
    }

    /// Build the frame with a transient new text draft inserted before it exists in core.
    pub(crate) fn frame_with_new_text_draft(
        &mut self,
        content: &DocumentView<'_>,
        document: &Document,
        draft: NewTextDraft<'_>,
    ) -> Option<GpuDocumentFrame> {
        GpuDocumentFrame::with_new_text_draft(content, document, &mut self.shape_text, draft)
    }

    /// Drop every bitmap cached for one document, as on close or replace.
    pub(crate) fn evict_document(&mut self, doc_id: &str) {
        self.shape_text.evict_document(doc_id);
        #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
        if let Some(backend) = &mut self.backend {
            backend.clear_resident_fallbacks();
        }
    }

    /// Bind resident fallbacks to the active document; a switch forgets them.
    #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
    pub(crate) fn set_document(&mut self, document_id: &str) {
        if self.document_id.as_deref() == Some(document_id) {
            return;
        }
        self.document_id = Some(document_id.to_owned());
        if let Some(backend) = &mut self.backend {
            backend.clear_resident_fallbacks();
        }
    }

    /// Platforms without a GPU backend have no resident fallbacks to rebind.
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    pub(crate) fn set_document(&mut self, _document_id: &str) {}

    /// Bytes held by the shape and text bitmap cache.
    pub(crate) fn cache_bytes(&self) -> u64 {
        self.shape_text.bytes()
    }

    /// Re-bound the shape and text bitmap cache, evicting the oldest first.
    pub(crate) fn set_cache_budget(&mut self, max_bytes: u64) {
        self.shape_text.set_max_bytes(max_bytes);
    }

    /// Drop every cached bitmap but keep the configured budget.
    pub(crate) fn clear_shape_text_cache(&mut self) {
        self.shape_text.clear();
    }

    /// Drop cached bitmaps of every document except the active one.
    pub(crate) fn evict_inactive_documents(&mut self, keep: &str) {
        self.shape_text.evict_other_documents(keep);
    }

    /// Whether the GPU path is active and its last frame composed. The CPU
    /// canvas may stay stale only while this is true.
    pub(crate) fn healthy(&self) -> bool {
        #[cfg(test)]
        if self.forced_healthy {
            return true;
        }
        self.enabled && !self.failed && self.last_frame_ok
    }

    /// Whether the last frame skipped an upload for its time budget.
    pub(crate) fn uploads_deferred(&self) -> bool {
        self.uploads_deferred
    }

    /// Withdraw the last frame's success without disabling the path: the CPU
    /// takes over until a later frame composes.
    pub(crate) fn refuse(&mut self) {
        #[cfg(test)]
        {
            self.forced_healthy = false;
        }
        self.last_frame_ok = false;
    }

    /// Stand in for a composed GPU frame in mounted tests that have no device.
    #[cfg(test)]
    pub(crate) fn force_healthy_for_test(&mut self) {
        self.forced_healthy = true;
    }

    /// Reset device failure state when the host hands out a new device generation.
    #[cfg(any(windows, target_os = "macos"))]
    fn sync_device_generation(&mut self, generation: u64) {
        if self.generation != Some(generation) {
            self.backend = None;
            self.release_dynamic_texture();
            self.failed = false;
            self.generation = Some(generation);
        }
    }

    /// Whether a cached GPU present still belongs to the active GPU context.
    pub(crate) fn can_reuse_cached_present(&mut self) -> bool {
        #[cfg(target_os = "linux")]
        {
            let Some(context) = wgpu_context() else {
                self.backend = None;
                self.release_dynamic_texture();
                self.wgpu_device = None;
                return false;
            };
            self.sync_wgpu_context(&context) && self.dynamic_texture.is_some()
        }
        #[cfg(target_os = "macos")]
        {
            !self.failed && self.dynamic_texture.is_some()
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        {
            true
        }
    }

    /// Compose the frame, or refuse it and leave the CPU path in charge.
    #[cfg(any(windows, target_os = "macos"))]
    pub(crate) fn present(
        &mut self,
        window: &mut Window,
        frame: Option<&GpuDocumentFrame>,
        viewport: Viewport,
        active_layer: Option<usize>,
        crop: CropPreview,
    ) -> Option<GpuPresent> {
        self.last_frame_ok = false;
        self.uploads_deferred = false;
        if !self.enabled {
            return None;
        }
        let device = window.gpu_device()?;
        self.sync_device_generation(device.generation);
        if self.failed {
            return None;
        }
        let frame = frame?;
        self.sentinel.arm_probe();
        if self.backend.is_none() {
            #[cfg(windows)]
            let created = {
                let native = device
                    .native
                    .downcast_ref::<photrez_gpu::native::ID3D11Device>()?;
                GpuBackend::new(native, device.generation)
            };
            #[cfg(target_os = "macos")]
            let created = {
                type MetalDevicePair = (
                    photrez_gpu::native::Retained<
                        photrez_gpu::native::ProtocolObject<dyn photrez_gpu::native::MTLDevice>,
                    >,
                    photrez_gpu::native::Retained<
                        photrez_gpu::native::ProtocolObject<
                            dyn photrez_gpu::native::MTLCommandQueue,
                        >,
                    >,
                );
                let (native_device, native_queue) =
                    device.native.downcast_ref::<MetalDevicePair>()?;
                GpuBackend::new(
                    native_device.clone(),
                    native_queue.clone(),
                    device.generation,
                )
            };
            match created {
                Ok(backend) => self.backend = Some(backend),
                Err(_) => {
                    self.sentinel.disarm();
                    self.failed = true;
                    return None;
                }
            }
        }
        let backend = self.backend.as_mut()?;
        backend.set_crop_preview(crop);
        let composed = backend.compose(frame, viewport, active_layer);
        let uploads_deferred = backend.stats().uploads_deferred;
        match composed {
            Ok(presented) => {
                let tex_size = size(
                    DevicePixels(presented.width() as i32),
                    DevicePixels(presented.height() as i32),
                );
                #[cfg(windows)]
                let handle = GpuHandle::new(presented.view().clone());
                #[cfg(target_os = "macos")]
                let handle = GpuHandle::new(presented.texture().clone());
                let generation = presented.generation();
                let texture = match self.dynamic_texture {
                    Some(existing)
                        if window
                            .update_gpu_dynamic_texture(
                                existing,
                                tex_size,
                                handle.clone(),
                                generation,
                            )
                            .is_ok() =>
                    {
                        existing
                    }
                    _ => {
                        self.release_dynamic_texture();
                        let Ok(created) =
                            window.create_gpu_dynamic_texture(tex_size, handle, generation)
                        else {
                            self.sentinel.disarm();
                            return None;
                        };
                        self.dynamic_texture = Some(created);
                        created
                    }
                };
                self.sentinel.mark_present_ok();
                self.last_frame_ok = true;
                self.uploads_deferred = uploads_deferred;
                Some(GpuPresent {
                    texture,
                    size: tex_size,
                })
            }
            Err(error) => {
                self.sentinel.disarm();
                self.record_compose_error(&error);
                None
            }
        }
    }

    /// Observe device loss or replacement on Linux `wgpu`.
    #[cfg(target_os = "linux")]
    fn sync_wgpu_context(&mut self, context: &WgpuContext) -> bool {
        if context.device_lost() {
            self.backend = None;
            self.release_dynamic_texture();
            self.wgpu_device = None;
            self.failed = false;
            self.sentinel.disarm();
            return false;
        }
        let same_device = self
            .wgpu_device
            .as_ref()
            .is_some_and(|existing| Arc::ptr_eq(existing, &context.device));
        if !same_device {
            self.backend = None;
            self.release_dynamic_texture();
            self.failed = false;
            self.wgpu_generation = self.wgpu_generation.wrapping_add(1);
            self.wgpu_device = Some(Arc::clone(&context.device));
        }
        true
    }

    /// Compose the frame on Linux `wgpu`, or refuse it and leave the CPU path in charge.
    #[cfg(target_os = "linux")]
    pub(crate) fn present(
        &mut self,
        window: &mut Window,
        frame: Option<&GpuDocumentFrame>,
        viewport: Viewport,
        active_layer: Option<usize>,
        crop: CropPreview,
    ) -> Option<GpuPresent> {
        self.last_frame_ok = false;
        self.uploads_deferred = false;
        if !self.enabled {
            return None;
        }
        let context = wgpu_context()?;
        if !self.sync_wgpu_context(&context) || self.failed {
            return None;
        }
        let frame = frame?;
        self.sentinel.arm_probe();
        if self.backend.is_none() {
            match GpuBackend::new(
                Arc::clone(&context.device),
                Arc::clone(&context.queue),
                self.wgpu_generation,
            ) {
                Ok(backend) => self.backend = Some(backend),
                Err(_) => {
                    self.sentinel.disarm();
                    self.failed = true;
                    return None;
                }
            }
        }
        let max_dim = self.backend.as_ref()?.max_texture_dim();
        if viewport.texture_width == 0
            || viewport.texture_height == 0
            || viewport.texture_width > max_dim
            || viewport.texture_height > max_dim
        {
            self.sentinel.disarm();
            self.record_compose_error(&photrez_gpu::GpuError::TextureTooLarge {
                width: viewport.texture_width,
                height: viewport.texture_height,
            });
            return None;
        }
        let tex_size = size(
            DevicePixels(viewport.texture_width as i32),
            DevicePixels(viewport.texture_height as i32),
        );
        let dynamic_texture = match &self.dynamic_texture {
            Some((existing_size, existing)) if *existing_size == tex_size => Arc::clone(existing),
            _ => {
                self.release_dynamic_texture();
                let Ok(created) = context.create_dynamic_texture(tex_size) else {
                    self.sentinel.disarm();
                    self.failed = true;
                    self.backend = None;
                    return None;
                };
                let created = Arc::new(created);
                self.dynamic_texture = Some((tex_size, Arc::clone(&created)));
                created
            }
        };
        let target_format = context.color_texture_format();
        let backend = self.backend.as_mut()?;
        backend.set_crop_preview(crop);
        let mut compose_error: Option<photrez_gpu::GpuError> = None;
        let render_result = dynamic_texture.render(window, |view| {
            if let Err(error) =
                backend.compose_into(frame, viewport, active_layer, view, target_format)
            {
                compose_error = Some(error);
                return Err(std::io::Error::other("gpu viewport compose failed").into());
            }
            Ok(())
        });
        let uploads_deferred = backend.stats().uploads_deferred;
        match render_result {
            Ok(()) => {
                self.sentinel.mark_present_ok();
                self.last_frame_ok = true;
                self.uploads_deferred = uploads_deferred;
                Some(GpuPresent {
                    texture: Arc::downgrade(&dynamic_texture),
                    size: tex_size,
                })
            }
            Err(_) => {
                self.sentinel.disarm();
                if let Some(error) = compose_error {
                    self.record_compose_error(&error);
                } else {
                    self.failed = true;
                    self.backend = None;
                    self.release_dynamic_texture();
                }
                None
            }
        }
    }

    /// A per-document limit is retried; only a device failure retires the path.
    #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
    fn record_compose_error(&mut self, error: &photrez_gpu::GpuError) {
        if matches!(
            error,
            photrez_gpu::GpuError::TooManyLayers { .. }
                | photrez_gpu::GpuError::TextureTooLarge { .. }
                | photrez_gpu::GpuError::NoTextureBudget
        ) {
            return;
        }
        self.failed = true;
        self.backend = None;
        self.release_dynamic_texture();
    }

    /// Platforms without a GPU viewport backend stay on the CPU path.
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    pub(crate) fn present(
        &mut self,
        _window: &mut Window,
        _frame: Option<&GpuDocumentFrame>,
        _viewport: Viewport,
        _active_layer: Option<usize>,
        _crop: CropPreview,
    ) -> Option<GpuPresent> {
        self.last_frame_ok = false;
        self.uploads_deferred = false;
        None
    }
}

/// Bounded cache of rasterized shape and text layers for the GPU tile pool.
///
/// Keys cover layer content only. Transform, opacity, blend, and adjustment
/// live in `LayerDesc`, so previewing them reuses one bitmap and one set of
/// tile identities.
pub(crate) struct ShapeTextCache {
    entries: Vec<ShapeTextEntry>,
    bytes: u64,
    max_bytes: u64,
    rasters: u64,
}

struct ShapeTextEntry {
    doc_id: String,
    layer_id: String,
    content_hash: u64,
    width: u32,
    height: u32,
    state: Arc<StateNode>,
    /// Whether the display mips were built for this bitmap.
    mips_warm: bool,
}

impl ShapeTextCache {
    pub(crate) const MAX_BYTES: u64 = 64 * 1024 * 1024;
    const MAX_ENTRIES: usize = 32;

    pub(crate) fn new() -> Self {
        Self {
            entries: Vec::new(),
            bytes: 0,
            max_bytes: Self::MAX_BYTES,
            rasters: 0,
        }
    }

    /// Rasterizations performed so far.
    #[cfg(test)]
    fn rasters(&self) -> u64 {
        self.rasters
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.entries.len()
    }

    /// Drop every bitmap cached for one document, as on close or replace.
    pub(crate) fn evict_document(&mut self, doc_id: &str) {
        self.retain_documents(|other| other != doc_id);
    }

    /// Drop every bitmap cached for a document other than `keep`.
    pub(crate) fn evict_other_documents(&mut self, keep: &str) {
        self.retain_documents(|other| other == keep);
    }

    fn retain_documents(&mut self, keep: impl Fn(&str) -> bool) {
        let mut kept = Vec::with_capacity(self.entries.len());
        for entry in self.entries.drain(..) {
            if keep(&entry.doc_id) {
                kept.push(entry);
            } else {
                self.bytes -= entry_bytes(&entry);
            }
        }
        self.entries = kept;
    }

    /// Bytes held by the cached bitmaps.
    pub(crate) fn bytes(&self) -> u64 {
        self.bytes
    }

    /// Drop every entry; the configured maximum stays.
    pub(crate) fn clear(&mut self) {
        self.entries.clear();
        self.bytes = 0;
    }

    /// Re-bound the cache and evict the oldest entries down to it.
    pub(crate) fn set_max_bytes(&mut self, max_bytes: u64) {
        self.max_bytes = max_bytes;
        self.trim();
    }

    fn trim(&mut self) {
        // Keep the newest entry: a deferred mip gather stores its progress in
        // this block, and evicting it restarts the gather every frame. One
        // bitmap is the bounded exception; the memory policy sees its bytes.
        while self.entries.len() > 1
            && (self.bytes > self.max_bytes || self.entries.len() > Self::MAX_ENTRIES)
        {
            let oldest = self.entries.remove(0);
            self.bytes -= entry_bytes(&oldest);
        }
    }

    /// The cached bitmap for this content, or a fresh rasterization of it.
    /// `warm_mips` builds the display mips now; a lazy entry warms on a later
    /// request, so live drafts stay cheap while a commit still pays once.
    fn cached(
        &mut self,
        doc_id: &str,
        layer_id: &str,
        content_hash: u64,
        warm_mips: bool,
        build: impl FnOnce() -> Option<(u32, u32, Vec<u8>)>,
    ) -> Option<(u32, u32, Arc<StateNode>)> {
        if let Some(index) = self.entries.iter().position(|entry| {
            entry.doc_id == doc_id
                && entry.layer_id == layer_id
                && entry.content_hash == content_hash
        }) {
            let mut entry = self.entries.remove(index);
            if warm_mips && !entry.mips_warm {
                entry.state.grid.prewarm_mips();
                entry.mips_warm = true;
            }
            let hit = (entry.width, entry.height, Arc::clone(&entry.state));
            self.entries.push(entry);
            return Some(hit);
        }
        let (width, height, pixels) = build()?;
        let state = state_from_bitmap(width, height, &pixels, warm_mips)?;
        self.rasters += 1;
        self.bytes += u64::from(width) * u64::from(height) * 4;
        self.entries.push(ShapeTextEntry {
            doc_id: doc_id.to_owned(),
            layer_id: layer_id.to_owned(),
            content_hash,
            width,
            height,
            state: Arc::clone(&state),
            mips_warm: warm_mips,
        });
        self.trim();
        Some((width, height, state))
    }
}

fn entry_bytes(entry: &ShapeTextEntry) -> u64 {
    u64::from(entry.width) * u64::from(entry.height) * 4
}

/// Wrap one rasterized straight-alpha bitmap as an immutable tile state.
fn state_from_bitmap(
    width: u32,
    height: u32,
    pixels: &[u8],
    warm_mips: bool,
) -> Option<Arc<StateNode>> {
    if width == 0 || height == 0 || pixels.len() != width as usize * height as usize * 4 {
        return None;
    }
    let grid = TileGrid::from_row_major(width, height, pixels);
    // Large committed bitmaps warm their display mips so Frame 1 never gathers
    // them live; a live draft stays lazy.
    if warm_mips && (width > 256 || height > 256) {
        grid.prewarm_mips();
    }
    Some(Arc::new(StateNode::new(grid, 0)))
}

/// One layer of an owned frame: metadata plus the immutable tile and mask states.
struct GpuLayer {
    desc: LayerDesc,
    state: Arc<StateNode>,
    mask_state: Option<Arc<MaskStateNode>>,
    canonical_transform: Option<(Transform2D, (f64, f64))>,
    canonical_mask: Option<LayerMaskMeta>,
    /// Content-derived base for preview tile ids. A rebuilt preview keeps its
    /// upload key, so a deferred mip upload resumes after a cache eviction.
    preview_key: Option<u64>,
}

impl GpuLayer {
    fn block_id(&self, tx: u32, ty: u32, allocated: u64) -> u64 {
        match self.preview_key {
            Some(key) => {
                let mut id = key;
                id ^= u64::from(tx).wrapping_mul(0x9E37_79B9_7F4A_7C15);
                id ^= u64::from(ty).wrapping_mul(0xC2B2_AE3D_27D4_EB4F);
                // Above the allocator's range, so a preview never aliases a
                // document tile.
                id | (1 << 63)
            }
            None => allocated,
        }
    }
}

/// Identity of one preview's content, independent of the bitmap allocation.
fn preview_key(doc_id: &str, layer_id: &str, content_hash: u64) -> u64 {
    let mut bytes = Vec::with_capacity(doc_id.len() + layer_id.len() + 9);
    bytes.extend_from_slice(doc_id.as_bytes());
    bytes.push(0);
    bytes.extend_from_slice(layer_id.as_bytes());
    bytes.extend_from_slice(&content_hash.to_le_bytes());
    fnv(&bytes)
}

fn transform_is_finite(transform: &Transform2D) -> bool {
    transform.x.is_finite()
        && transform.y.is_finite()
        && transform.scale_x.is_finite()
        && transform.scale_y.is_finite()
        && transform.rotation.is_finite()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum BuildClipBaseState {
    Hidden,
    Visible,
}

/// Transient text draft for a newly clicked text layer not yet committed to core.
pub(crate) struct NewTextDraft<'a> {
    pub layer_id: &'a str,
    pub insert_index: usize,
    pub doc_x: f64,
    pub doc_y: f64,
    pub data: &'a TextData,
}

/// A frame that owns everything it reads, so it outlives the document borrow.
pub(crate) struct GpuDocumentFrame {
    layers: Vec<GpuLayer>,
    live_stroke_layer: Option<usize>,
}

impl GpuDocumentFrame {
    /// Build a frame from a raster, shape, or text layer stack. Shape and text
    /// layers rasterize through the same CPU routines the compositor uses, and
    /// the cache keeps one bitmap per unchanged content.
    pub(crate) fn new(
        content: &DocumentView<'_>,
        document: &Document,
        cache: &mut ShapeTextCache,
    ) -> Option<Self> {
        Self::build(content, document, cache, None, None)
    }

    /// The frame with one layer's text read from a live draft, not the committed content.
    pub(crate) fn with_text_draft(
        content: &DocumentView<'_>,
        document: &Document,
        cache: &mut ShapeTextCache,
        text_draft: (&str, &TextData),
    ) -> Option<Self> {
        Self::build(content, document, cache, Some(text_draft), None)
    }

    /// The frame with one layer's shape read from a live draft, not the committed content.
    pub(crate) fn with_shape_draft(
        content: &DocumentView<'_>,
        document: &Document,
        cache: &mut ShapeTextCache,
        shape_draft: (&str, &photrez_core::document::layer_params::ShapeParams),
    ) -> Option<Self> {
        Self::build(content, document, cache, None, Some(shape_draft))
    }

    /// The frame with a transient new text layer rasterized at its planned stack position.
    pub(crate) fn with_new_text_draft(
        content: &DocumentView<'_>,
        document: &Document,
        cache: &mut ShapeTextCache,
        draft: NewTextDraft<'_>,
    ) -> Option<Self> {
        let planned_draft = if draft.data.content.trim().is_empty() {
            None
        } else {
            let hash = fnv(&serde_json::to_vec(draft.data).ok()?);
            let (width, height, state) =
                cache.cached(content.id, draft.layer_id, hash, false, || {
                    photrez_core::render::rasterize_text_preview(draft.data, Some(crate::INTER))
                })?;
            let draft_layer = GpuLayer {
                desc: LayerDesc {
                    uid: layer_uid(draft.layer_id),
                    width,
                    height,
                    opacity: 255,
                    blend: BlendMode::Normal,
                    adjustment: adjustment(None),
                    transform: layer_transform(&Transform2D {
                        x: draft.doc_x,
                        y: draft.doc_y,
                        scale_x: 1.0,
                        scale_y: 1.0,
                        rotation: 0.0,
                        flip_h: false,
                        flip_v: false,
                    }),
                    visible: true,
                    mask: None,
                    clipping_mask: false,
                },
                state,
                mask_state: None,
                canonical_transform: None,
                canonical_mask: None,
                preview_key: Some(preview_key(content.id, draft.layer_id, hash)),
            };
            Some((draft.insert_index.min(content.layers.len()), draft_layer))
        };
        Self::build_with_draft(content, document, cache, None, None, planned_draft)
    }

    fn build(
        content: &DocumentView<'_>,
        document: &Document,
        cache: &mut ShapeTextCache,
        text_draft: Option<(&str, &TextData)>,
        shape_draft: Option<(&str, &photrez_core::document::layer_params::ShapeParams)>,
    ) -> Option<Self> {
        Self::build_with_draft(content, document, cache, text_draft, shape_draft, None)
    }

    fn build_with_draft(
        content: &DocumentView<'_>,
        document: &Document,
        cache: &mut ShapeTextCache,
        text_draft: Option<(&str, &TextData)>,
        shape_draft: Option<(&str, &photrez_core::document::layer_params::ShapeParams)>,
        mut new_text_draft: Option<(usize, GpuLayer)>,
    ) -> Option<Self> {
        let extra = usize::from(new_text_draft.is_some());
        let mut layers = Vec::with_capacity(content.layers.len() + extra);
        let mut base_state: Option<BuildClipBaseState> = None;
        if let Some((insert_top_index, _)) = new_text_draft.as_ref()
            && *insert_top_index == content.layers.len()
            && let Some((_, draft_layer)) = new_text_draft.take()
        {
            layers.push(draft_layer);
            base_state = Some(BuildClipBaseState::Visible);
        }
        // Content lists layers top first; the compositor paints bottom first.
        for (top_index, layer) in content.layers.iter().enumerate().rev() {
            let is_clipped = layer.is_clipped();
            if !layer.opacity.is_finite() || !transform_is_finite(&layer.transform) {
                return None;
            }
            let mut push_layer = true;
            if !layer.visible {
                if !is_clipped {
                    base_state = Some(BuildClipBaseState::Hidden);
                }
                push_layer = false;
            } else if is_clipped && matches!(base_state, Some(BuildClipBaseState::Hidden)) {
                push_layer = false;
            }

            if push_layer {
                let (gpu_mask, mask_state, canonical_mask) = if let Some(meta) = layer.mask.as_ref()
                {
                    if meta.enabled {
                        if !transform_is_finite(&meta.transform) {
                            return None;
                        }
                        let mask_state = document.get_mask(&layer.id).map(|m| m.current_state());
                        let is_uniform = mask_state
                            .as_ref()
                            .is_none_or(|state| state.grid.is_uniform());
                        let gpu_mask = GpuLayerMask {
                            enabled: true,
                            inverted: meta.inverted,
                            default_value: meta.default_value,
                            width: meta.width,
                            height: meta.height,
                            transform: layer_transform(&meta.transform),
                            is_uniform,
                        };
                        if gpu_mask.is_fully_hidden() {
                            if !is_clipped {
                                base_state = Some(BuildClipBaseState::Hidden);
                            }
                            push_layer = false;
                        }
                        if !push_layer || gpu_mask.is_identity() {
                            (None, None, None)
                        } else {
                            (Some(gpu_mask), mask_state, Some(meta.clone()))
                        }
                    } else {
                        (None, None, None)
                    }
                } else {
                    (None, None, None)
                };

                if push_layer {
                    let (width, height, state, preview_key) = match layer.layer_type {
                        LayerType::Raster => {
                            let canonical = document.get_layer(&layer.id)?;
                            (
                                canonical.width,
                                canonical.height,
                                canonical.current_state(),
                                None,
                            )
                        }
                        LayerType::Shape => {
                            let (params, is_draft) = match shape_draft {
                                Some((id, draft)) if id == layer.id.as_str() => (draft, true),
                                _ => (layer.shape_params.as_ref()?, false),
                            };
                            let hash = fnv(&serde_json::to_vec(params).ok()?);
                            let (width, height, state) =
                                cache.cached(content.id, &layer.id, hash, !is_draft, || {
                                    photrez_core::render::rasterize_shape_preview(params)
                                })?;
                            (
                                width,
                                height,
                                state,
                                Some(preview_key(content.id, &layer.id, hash)),
                            )
                        }
                        LayerType::Text => {
                            let (data, is_draft) = match text_draft {
                                Some((id, draft)) if id == layer.id.as_str() => (draft, true),
                                _ => (layer.text_data.as_ref()?, false),
                            };
                            let hash = fnv(&serde_json::to_vec(data).ok()?);
                            // A live draft skips the display mips; the commit warms them
                            // once through the same cache entry.
                            let (width, height, state) =
                                cache.cached(content.id, &layer.id, hash, !is_draft, || {
                                    // Blank text paints nothing; the compositor draws it as 1x1 clear.
                                    if data.content.trim().is_empty() {
                                        return Some((1, 1, vec![0, 0, 0, 0]));
                                    }
                                    photrez_core::render::rasterize_text_preview(
                                        data,
                                        Some(crate::INTER),
                                    )
                                })?;
                            (
                                width,
                                height,
                                state,
                                Some(preview_key(content.id, &layer.id, hash)),
                            )
                        }
                        _ => return None,
                    };
                    let frame_size = crate::app::transform_geometry::layer_frame_size(layer);
                    layers.push(GpuLayer {
                        desc: LayerDesc {
                            uid: layer_uid(&layer.id),
                            width,
                            height,
                            opacity: (layer.opacity.clamp(0.0, 1.0) * 255.0).round() as u8,
                            blend: blend_mode(&layer.blend_mode),
                            adjustment: adjustment(layer.basic_adjustment.as_ref()),
                            transform: layer_transform(&layer.transform),
                            visible: true,
                            mask: gpu_mask,
                            clipping_mask: is_clipped,
                        },
                        state,
                        mask_state,
                        canonical_transform: Some((layer.transform.clone(), frame_size)),
                        canonical_mask,
                        preview_key,
                    });
                    if !is_clipped {
                        base_state = Some(BuildClipBaseState::Visible);
                    }
                }
            }

            if let Some((insert_top_index, _)) = new_text_draft.as_ref()
                && *insert_top_index == top_index
                && let Some((_, draft_layer)) = new_text_draft.take()
            {
                layers.push(draft_layer);
                base_state = Some(BuildClipBaseState::Visible);
            }
        }
        Some(Self {
            layers,
            live_stroke_layer: None,
        })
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
            if let (Some((old_transform, frame_size)), Some(canonical_mask), Some(gpu_mask)) = (
                layer.canonical_transform.as_ref(),
                layer.canonical_mask.as_ref(),
                layer.desc.mask.as_mut(),
            ) {
                let mut preview_mask = canonical_mask.clone();
                photrez_core::apply_linked_mask_transform_delta(
                    old_transform,
                    transform,
                    *frame_size,
                    &mut preview_mask,
                );
                gpu_mask.transform = layer_transform(&preview_mask.transform);
            }
        }
    }

    /// Replace one layer's tile state for this frame, e.g. a live brush stroke.
    pub(crate) fn override_layer_state(&mut self, layer: usize, state: Arc<StateNode>) {
        if let Some(entry) = self.layers.get_mut(layer) {
            entry.state = state;
            entry.preview_key = None;
            self.live_stroke_layer = Some(layer);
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
        let entry = self.layers.get(layer)?;
        let block = entry.state.grid.tile_block(tx, ty)?;
        let (width, height) = block.mip_dims(lod);
        Some(TileData {
            block_id: entry.block_id(tx, ty, block.id()),
            width,
            height,
            pixels: block.mip(lod)?,
        })
    }

    fn tile_block_id(&self, layer: usize, tx: u32, ty: u32) -> Option<u64> {
        let entry = self.layers.get(layer)?;
        Some(entry.block_id(tx, ty, entry.state.grid.tile_block(tx, ty)?.id()))
    }

    fn mask_tile(&self, layer: usize, tx: u32, ty: u32) -> Option<MaskTileData<'_>> {
        let entry = self.layers.get(layer)?;
        let block = entry.mask_state.as_ref()?.grid.tile_block(tx, ty)?;
        Some(MaskTileData {
            block_id: block.id(),
            width: block.width(),
            height: block.height(),
            pixels: block.bytes(),
        })
    }

    fn mask_tile_block_id(&self, layer: usize, tx: u32, ty: u32) -> Option<u64> {
        let entry = self.layers.get(layer)?;
        Some(entry.mask_state.as_ref()?.grid.tile_block(tx, ty)?.id())
    }

    fn layer_requires_complete_upload(&self, layer: usize) -> bool {
        self.live_stroke_layer == Some(layer)
    }
}

/// Viewport for a canvas element: the page rectangle in device pixels.
pub(crate) fn viewport(
    bounds: Bounds<Pixels>,
    scale_factor: f32,
    document: (u32, u32),
    page: (f32, f32, f32, f32),
) -> Viewport {
    let origin_x = f32::from(bounds.origin.x);
    let origin_y = f32::from(bounds.origin.y);
    let (page_x, page_y, page_w, page_h) = crate::display::canvas_bridge::snapped_page_rect(
        origin_x + page.0,
        origin_y + page.1,
        page.2,
        page.3,
        scale_factor,
    );
    // The texture origin is snapped by the host: derive the page from absolute edges.
    let to_device = |value: f32| (value * scale_factor).round();
    let left = to_device(page_x);
    let top = to_device(page_y);
    let origin_left = to_device(crate::display::canvas_bridge::snap_edge(
        origin_x,
        scale_factor,
    ));
    let origin_top = to_device(crate::display::canvas_bridge::snap_edge(
        origin_y,
        scale_factor,
    ));
    Viewport {
        texture_width: device_edge(bounds.size.width, scale_factor),
        texture_height: device_edge(bounds.size.height, scale_factor),
        document_width: document.0,
        document_height: document.1,
        page_x: left - origin_left,
        page_y: top - origin_top,
        page_width: to_device(page_x + page_w) - left,
        page_height: to_device(page_y + page_h) - top,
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

fn fnv(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in bytes {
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
            mask: None,
            clipping_mask: None,
        }
    }

    #[test]
    fn active_mask_and_clipping_mask_build_valid_gpu_frames_and_filter_hidden_runs() {
        let mut document = Document::new();
        document
            .add_layer("base", 4, 4, vec![255; 64])
            .expect("seed base");
        document
            .add_layer("top", 4, 4, vec![255; 64])
            .expect("seed top");
        document
            .add_mask_from_row_major("top", 4, 4, 255, &[128u8; 16])
            .expect("seed top mask");

        let mut cache = ShapeTextCache::new();
        let base = raster_layer("base");
        let mut masked = raster_layer("top");
        masked.mask = Some(photrez_core::document::content::LayerMaskMeta {
            enabled: true,
            inverted: false,
            linked: true,
            default_value: 255,
            width: 4,
            height: 4,
            transform: Transform2D {
                x: 0.0,
                y: 0.0,
                scale_x: 1.0,
                scale_y: 1.0,
                rotation: 0.0,
                flip_h: false,
                flip_v: false,
            },
        });
        let masked_layers = vec![Arc::new(masked.clone()), Arc::new(base.clone())];
        let view = DocumentView {
            id: "doc",
            name: "doc",
            width: 4.0,
            height: 4.0,
            layers: &masked_layers,
            selection: None,
        };
        let mut frame = GpuDocumentFrame::new(&view, &document, &mut cache)
            .expect("active painted mask must build a GPU frame");
        assert_eq!(frame.layer_count(), 2);
        let top_mask = frame.layer(1).mask.expect("top mask present");
        assert!(!top_mask.is_uniform);
        assert!(frame.mask_tile(1, 0, 0).is_some());
        assert!(frame.mask_tile_block_id(1, 0, 0).is_some());

        // Linked mask follows live transform preview delta.
        let moved = Transform2D {
            x: 10.0,
            y: -5.0,
            scale_x: 1.0,
            scale_y: 1.0,
            rotation: 0.0,
            flip_h: false,
            flip_v: false,
        };
        frame.override_transform(1, &moved);
        let shifted_mask = frame.layer(1).mask.expect("shifted mask");
        assert_eq!(shifted_mask.transform.x, 10.0);
        assert_eq!(shifted_mask.transform.y, -5.0);

        // Disabled mask stays on GPU with no active mask.
        let mut disabled_mask = masked;
        if let Some(mask) = disabled_mask.mask.as_mut() {
            mask.enabled = false;
        }
        let disabled_layers = vec![Arc::new(disabled_mask), Arc::new(base.clone())];
        let disabled_view = DocumentView {
            layers: &disabled_layers,
            ..view
        };
        let disabled_frame = GpuDocumentFrame::new(&disabled_view, &document, &mut cache)
            .expect("disabled mask stays on GPU");
        assert!(disabled_frame.layer(1).mask.is_none());

        // Clipped layer builds on GPU; hiding its base hides both base and clipped child.
        let mut clipped = raster_layer("top");
        clipped.clipping_mask = Some(true);
        let clipped_layers = vec![Arc::new(clipped.clone()), Arc::new(base.clone())];
        let clipped_view = DocumentView {
            layers: &clipped_layers,
            ..view
        };
        let clipped_frame = GpuDocumentFrame::new(&clipped_view, &document, &mut cache)
            .expect("clipping mask builds on GPU");
        assert_eq!(clipped_frame.layer_count(), 2);
        assert!(clipped_frame.layer(1).clipping_mask);

        let mut hidden_base = base;
        hidden_base.visible = false;
        let hidden_layers = vec![Arc::new(clipped), Arc::new(hidden_base)];
        let hidden_view = DocumentView {
            layers: &hidden_layers,
            ..view
        };
        let hidden_frame = GpuDocumentFrame::new(&hidden_view, &document, &mut cache)
            .expect("hidden clipping run builds empty GPU frame");
        assert_eq!(hidden_frame.layer_count(), 0);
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
                .add_layer(id, 4, 4, vec![0; 4 * 4 * 4])
                .expect("layer");
        }
        let frame =
            GpuDocumentFrame::new(&view, &document, &mut ShapeTextCache::new()).expect("frame");
        let order: Vec<u64> = frame.layers.iter().map(|layer| layer.desc.uid).collect();
        assert_eq!(
            order,
            [layer_uid("bottom"), layer_uid("middle"), layer_uid("top")]
        );
    }

    #[test]
    fn a_refused_frame_withdraws_health_but_keeps_the_opt_in() {
        let mut viewport = GpuViewport::new(ViewportMode::Auto);
        viewport.enabled = true;
        viewport.failed = false;
        viewport.last_frame_ok = true;
        viewport.refuse();
        assert!(!viewport.healthy());
        assert!(viewport.enabled, "a refusal is not a permanent failure");
    }

    #[cfg(any(windows, target_os = "linux"))]
    #[test]
    fn a_resource_limit_refusal_keeps_the_gpu_path_alive() {
        let mut viewport = GpuViewport::new(ViewportMode::Auto);
        for error in [
            photrez_gpu::GpuError::TooManyLayers { layers: 300 },
            photrez_gpu::GpuError::TextureTooLarge {
                width: 9000,
                height: 9000,
            },
            photrez_gpu::GpuError::NoTextureBudget,
        ] {
            viewport.failed = false;
            viewport.record_compose_error(&error);
            assert!(
                !viewport.failed,
                "{error} is a per-document refusal, not a dead device"
            );
        }
        viewport.record_compose_error(&photrez_gpu::GpuError::SimulatedFailure);
        assert!(viewport.failed, "a device failure retires the GPU path");
        viewport.failed = false;
        viewport.record_compose_error(&photrez_gpu::GpuError::SelfTestFailed("mismatch".into()));
        assert!(viewport.failed, "a self-test failure retires the GPU path");
    }

    #[cfg(windows)]
    #[test]
    fn a_new_device_generation_clears_a_previous_device_failure() {
        let mut viewport = GpuViewport::new(ViewportMode::Auto);
        viewport.sync_device_generation(1);
        viewport.record_compose_error(&photrez_gpu::GpuError::SimulatedFailure);
        assert!(viewport.failed);
        viewport.sync_device_generation(1);
        assert!(viewport.failed, "same generation stays failed");
        viewport.sync_device_generation(2);
        assert!(!viewport.failed, "new generation retries the GPU path");
        assert_eq!(viewport.generation, Some(2));
    }

    #[test]
    fn switching_to_cpu_drops_gpu_health_and_switching_back_re_enables() {
        let mut viewport = GpuViewport::new(ViewportMode::Auto);
        viewport.enabled = true;
        viewport.last_frame_ok = true;
        viewport.set_mode(ViewportMode::Cpu);
        assert!(!viewport.enabled());
        assert!(!viewport.healthy());
        viewport.set_mode(ViewportMode::Auto);
        assert_eq!(
            viewport.enabled(),
            photrez_gpu::PLATFORM_SUPPORTS_GPU_BACKEND,
            "platforms without a GPU backend stay CPU-only"
        );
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
            .add_layer("only", 4, 4, vec![3; 4 * 4 * 4])
            .expect("layer");
        let first = GpuDocumentFrame::new(&view, &document, &mut ShapeTextCache::new())
            .expect("frame")
            .tile_block_id(0, 0, 0);
        document
            .add_layer("only", 4, 4, vec![7; 4 * 4 * 4])
            .expect("layer");
        let second = GpuDocumentFrame::new(&view, &document, &mut ShapeTextCache::new())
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

    #[test]
    fn the_viewport_page_snaps_to_device_pixels() {
        let bounds = Bounds {
            origin: point(px(0.), px(0.)),
            size: gpui_kit::size(px(200.), px(100.)),
        };
        let viewport = viewport(bounds, 1.25, (4000, 3000), (13.3, 71.125, 123.45, 67.89));
        for edge in [
            viewport.page_x,
            viewport.page_y,
            viewport.page_x + viewport.page_width,
            viewport.page_y + viewport.page_height,
        ] {
            assert_eq!(edge, edge.round(), "{edge} is a whole device pixel");
        }
    }

    #[test]
    fn a_large_cached_bitmap_warms_its_display_mips() {
        let large = vec![255u8; 300 * 300 * 4];
        let state = state_from_bitmap(300, 300, &large, true).expect("large state");
        let block = state.grid.tile_block(0, 0).expect("stored tile");
        for lod in 1..=3 {
            assert!(block.mip_initialized(lod), "LOD {lod} is warm");
        }
        let small = vec![255u8; 256 * 256 * 4];
        let state = state_from_bitmap(256, 256, &small, true).expect("small state");
        assert!(
            !state
                .grid
                .tile_block(0, 0)
                .expect("tile")
                .mip_initialized(1),
            "a single-tile bitmap stays lazy"
        );
    }

    #[test]
    fn a_lazy_bitmap_warms_its_mips_when_a_commit_asks() {
        let large = vec![255u8; 300 * 300 * 4];
        let lazy = state_from_bitmap(300, 300, &large, false).expect("lazy state");
        assert!(
            !lazy.grid.tile_block(0, 0).expect("tile").mip_initialized(1),
            "a live draft does not build mips"
        );
        let mut cache = ShapeTextCache::new();
        let hash = 7;
        let (_, _, draft) = cache
            .cached("doc", "text", hash, false, || {
                Some((300, 300, large.clone()))
            })
            .expect("draft cached");
        assert!(
            !draft
                .grid
                .tile_block(0, 0)
                .expect("tile")
                .mip_initialized(1)
        );
        let (_, _, committed) = cache
            .cached("doc", "text", hash, true, || {
                unreachable!("a hit rebuilds nothing")
            })
            .expect("commit hits the draft entry");
        for lod in 1..=3 {
            assert!(
                committed
                    .grid
                    .tile_block(0, 0)
                    .expect("tile")
                    .mip_initialized(lod),
                "the commit warms LOD {lod} once"
            );
        }
    }

    #[test]
    fn the_viewport_page_follows_the_snapped_canvas_origin() {
        let bounds = Bounds {
            origin: point(px(122.5), px(122.5)),
            size: gpui_kit::size(px(200.), px(100.)),
        };
        let viewport = viewport(bounds, 1.25, (300, 260), (0.0, 0.6, 10.0, 10.8));
        let origin = crate::display::canvas_bridge::snap_edge(122.5, 1.25);
        let expected_top = crate::display::canvas_bridge::snap_edge(122.5 + 0.6, 1.25) - origin;
        let expected_bottom =
            crate::display::canvas_bridge::snap_edge(122.5 + 0.6 + 10.8, 1.25) - origin;
        assert!((viewport.page_y - expected_top * 1.25).abs() < 1e-4);
        assert!((viewport.page_y + viewport.page_height - expected_bottom * 1.25).abs() < 1e-4);
    }

    fn shape_params() -> photrez_core::document::layer_params::ShapeParams {
        use photrez_core::document::layer_params::{
            ShapeFill, ShapeFillKind, ShapeKind, ShapeParams,
        };
        ShapeParams {
            kind: ShapeKind::Rect,
            width: 6.0,
            height: 5.0,
            radius: 1.0,
            fill: ShapeFill {
                kind: ShapeFillKind::Solid,
                color: "#ff0000".to_owned(),
                gradient: None,
            },
            ..ShapeParams::default()
        }
    }

    fn text_data(content: &str) -> photrez_core::document::layer_params::TextData {
        photrez_core::document::layer_params::TextData {
            content: content.to_owned(),
            font_size: 18.0,
            ..Default::default()
        }
    }

    fn shape_layer(
        id: &str,
        params: photrez_core::document::layer_params::ShapeParams,
    ) -> PtzLayer {
        let mut layer = raster_layer(id);
        layer.layer_type = LayerType::Shape;
        layer.shape_params = Some(params);
        layer
    }

    fn text_layer(id: &str, data: photrez_core::document::layer_params::TextData) -> PtzLayer {
        let mut layer = raster_layer(id);
        layer.layer_type = LayerType::Text;
        layer.text_data = Some(data);
        layer
    }

    fn view_of(layers: &[Arc<PtzLayer>]) -> DocumentView<'_> {
        DocumentView {
            id: "doc",
            name: "Doc",
            width: 64.0,
            height: 64.0,
            layers,
            selection: None,
        }
    }

    #[test]
    fn a_mixed_stack_rasterizes_shape_and_text_like_the_compositor() {
        let shape = shape_params();
        let text = text_data("Hi");
        let layers = [
            Arc::new(text_layer("text", text.clone())),
            Arc::new(shape_layer("shape", shape.clone())),
            Arc::new(raster_layer("raster")),
        ];
        let view = view_of(&layers);
        let mut document = Document::new();
        document
            .add_layer("raster", 4, 4, vec![9; 4 * 4 * 4])
            .expect("layer");
        let mut cache = ShapeTextCache::new();
        let frame = GpuDocumentFrame::new(&view, &document, &mut cache).expect("mixed frame");
        assert_eq!(frame.layer_count(), 3);

        let (shape_w, shape_h, shape_px) =
            photrez_core::render::rasterize_shape_preview(&shape).expect("shape bitmap");
        let desc = frame.layer(1);
        assert_eq!((desc.width, desc.height), (shape_w, shape_h));
        let tile = frame.tile(1, 0, 0, 0).expect("shape tile");
        assert_eq!((tile.width, tile.height), (shape_w, shape_h));
        assert_eq!(tile.pixels, shape_px.as_slice());

        let (text_w, text_h, text_px) =
            photrez_core::render::rasterize_text_preview(&text, Some(crate::INTER))
                .expect("text bitmap");
        let desc = frame.layer(2);
        assert_eq!((desc.width, desc.height), (text_w, text_h));
        let tile = frame.tile(2, 0, 0, 0).expect("text tile");
        assert_eq!((tile.width, tile.height), (text_w, text_h));
        assert_eq!(tile.pixels, text_px.as_slice());
    }

    #[test]
    fn empty_text_is_a_one_pixel_clear_layer() {
        let layers = [Arc::new(text_layer("text", text_data("")))];
        let frame = GpuDocumentFrame::new(
            &view_of(&layers),
            &Document::new(),
            &mut ShapeTextCache::new(),
        )
        .expect("frame");
        let desc = frame.layer(0);
        assert_eq!((desc.width, desc.height), (1, 1));
        assert_eq!(
            frame.tile_block_id(0, 0, 0),
            None,
            "clear text owns no tile"
        );
    }

    #[test]
    fn whitespace_text_is_a_one_pixel_clear_layer() {
        let layers = [Arc::new(text_layer("text", text_data(" ")))];
        let frame = GpuDocumentFrame::new(
            &view_of(&layers),
            &Document::new(),
            &mut ShapeTextCache::new(),
        )
        .expect("a blank draft keeps the frame alive");
        let desc = frame.layer(0);
        assert_eq!((desc.width, desc.height), (1, 1));
    }

    #[test]
    fn previews_reuse_the_cached_bitmap_and_tile_identity() {
        let shape = shape_params();
        let document = Document::new();
        let mut cache = ShapeTextCache::new();
        let first_layers = [Arc::new(shape_layer("shape", shape.clone()))];
        let first =
            GpuDocumentFrame::new(&view_of(&first_layers), &document, &mut cache).expect("frame");
        let id = first.tile_block_id(0, 0, 0);
        assert!(id.is_some());
        assert_eq!(cache.rasters(), 1);

        let mut moved = shape_layer("shape", shape);
        moved.transform.x = 12.0;
        moved.opacity = 0.5;
        moved.blend_mode = CoreBlendMode::Multiply;
        let moved_layers = [Arc::new(moved)];
        let mut second =
            GpuDocumentFrame::new(&view_of(&moved_layers), &document, &mut cache).expect("frame");
        assert_eq!(second.tile_block_id(0, 0, 0), id);
        assert_eq!(
            cache.rasters(),
            1,
            "a transform preview does not re-rasterize"
        );

        second.override_opacity(0, 0.3);
        second.override_adjustment(0, 0, 8.0);
        let transform = Transform2D {
            x: 3.0,
            y: 0.0,
            scale_x: 1.0,
            scale_y: 1.0,
            rotation: 0.0,
            flip_h: false,
            flip_v: false,
        };
        second.override_transform(0, &transform);
        assert_eq!(second.tile_block_id(0, 0, 0), id);
        assert_eq!(cache.rasters(), 1, "slider previews do not re-rasterize");
    }

    #[test]
    fn a_stroke_override_replaces_one_layer_state_without_touching_the_document() {
        let layers = [Arc::new(raster_layer("raster"))];
        let view = view_of(&layers);
        let mut document = Document::new();
        document
            .add_layer("raster", 512, 256, vec![7; 512 * 256 * 4])
            .expect("layer");
        let mut cache = ShapeTextCache::new();
        let mut frame = GpuDocumentFrame::new(&view, &document, &mut cache).expect("frame");
        let canonical_id = frame.tile_block_id(0, 0, 0).expect("canonical tile");
        let mut grid = document.get_layer("raster").expect("layer").grid().clone();
        grid.write_region(0, 0, 256, 256, &vec![9; 256 * 256 * 4]);
        let state = Arc::new(StateNode::new(grid, 1));
        frame.override_layer_state(0, state);
        assert_ne!(
            frame.tile_block_id(0, 0, 0),
            Some(canonical_id),
            "the overridden tile gets a fresh upload identity"
        );
        assert_eq!(frame.tile(0, 0, 0, 0).expect("tile").pixels[0], 9);
        assert_eq!(
            frame.tile(0, 0, 1, 0).expect("tile").pixels[0],
            7,
            "untouched tiles stay canonical"
        );
        assert_eq!(
            document.get_layer("raster").expect("layer").pixel_at(0, 0)[0],
            7,
            "the document is untouched"
        );
    }

    #[test]
    fn a_shape_edit_or_text_edit_invalidates_the_cached_bitmap() {
        let document = Document::new();
        let mut cache = ShapeTextCache::new();

        let layers = [Arc::new(shape_layer("shape", shape_params()))];
        let before = GpuDocumentFrame::new(&view_of(&layers), &document, &mut cache)
            .expect("frame")
            .tile_block_id(0, 0, 0);
        let mut edited = shape_params();
        edited.width = 9.0;
        let edited_layers = [Arc::new(shape_layer("shape", edited))];
        let after = GpuDocumentFrame::new(&view_of(&edited_layers), &document, &mut cache)
            .expect("frame")
            .tile_block_id(0, 0, 0);
        assert_ne!(before, after);
        assert_eq!(cache.rasters(), 2);

        let text_layers = [Arc::new(text_layer("text", text_data("A")))];
        let before = GpuDocumentFrame::new(&view_of(&text_layers), &document, &mut cache)
            .expect("frame")
            .tile_block_id(0, 0, 0);
        let edited_text = [Arc::new(text_layer("text", text_data("AB")))];
        let after =
            GpuDocumentFrame::new(&view_of(&edited_text), &document, &mut cache).expect("frame");
        assert_ne!(before, after.tile_block_id(0, 0, 0), "no stale glyph layer");
        assert_eq!(cache.rasters(), 4);
    }

    #[test]
    fn a_text_draft_replaces_the_committed_bitmap_in_the_frame() {
        let document = Document::new();
        let mut cache = ShapeTextCache::new();
        let layers = [Arc::new(text_layer("text", text_data("A")))];
        let committed =
            GpuDocumentFrame::new(&view_of(&layers), &document, &mut cache).expect("frame");
        let draft = text_data("AB");
        let with_draft = GpuDocumentFrame::with_text_draft(
            &view_of(&layers),
            &document,
            &mut cache,
            ("text", &draft),
        )
        .expect("draft frame");
        assert_ne!(
            committed.tile_block_id(0, 0, 0),
            with_draft.tile_block_id(0, 0, 0),
            "the frame paints the draft, not the committed glyphs"
        );
        let untouched = GpuDocumentFrame::with_text_draft(
            &view_of(&layers),
            &document,
            &mut cache,
            ("other", &draft),
        )
        .expect("frame");
        assert_eq!(
            untouched.tile_block_id(0, 0, 0),
            committed.tile_block_id(0, 0, 0),
            "a draft for another layer leaves this layer alone"
        );
    }

    #[test]
    fn closing_a_document_evicts_its_cached_bitmaps() {
        let document = Document::new();
        let mut cache = ShapeTextCache::new();
        let layers = [Arc::new(shape_layer("shape", shape_params()))];
        GpuDocumentFrame::new(&view_of(&layers), &document, &mut cache).expect("frame");
        assert_eq!(cache.len(), 1);
        cache.evict_document("doc");
        assert_eq!(cache.len(), 0);
        GpuDocumentFrame::new(&view_of(&layers), &document, &mut cache).expect("frame");
        assert_eq!(cache.rasters(), 2, "an evicted bitmap is rebuilt on demand");
    }

    #[test]
    fn the_cache_stays_bounded_and_evicts_the_least_recently_used() {
        let document = Document::new();
        let mut cache = ShapeTextCache::new();
        let layers = [Arc::new(text_layer("first", text_data("A")))];
        GpuDocumentFrame::new(&view_of(&layers), &document, &mut cache).expect("frame");
        // Every bitmap has the same size, so this budget fits exactly one.
        cache.set_max_bytes(cache.bytes());
        for id in ["second", "third"] {
            let layers = [Arc::new(text_layer(id, text_data("A")))];
            GpuDocumentFrame::new(&view_of(&layers), &document, &mut cache).expect("frame");
            assert_eq!(cache.len(), 1, "each insert evicts the previous bitmap");
        }
        assert_eq!(cache.rasters(), 3);
    }

    #[test]
    fn a_budget_below_one_bitmap_keeps_the_newest_entry() {
        let document = Document::new();
        let mut cache = ShapeTextCache::new();
        let layers = [Arc::new(shape_layer("shape", shape_params()))];
        GpuDocumentFrame::new(&view_of(&layers), &document, &mut cache).expect("frame");
        assert_eq!(cache.len(), 1);
        let bytes = cache.bytes();
        cache.set_max_bytes(0);
        assert_eq!(
            cache.len(),
            1,
            "the newest bitmap holds deferred mip progress"
        );
        assert_eq!(cache.bytes(), bytes);
    }

    #[test]
    fn a_rebuilt_preview_keeps_its_upload_key() {
        let document = Document::new();
        let mut cache = ShapeTextCache::new();
        let layers = [Arc::new(shape_layer("shape", shape_params()))];
        let first = GpuDocumentFrame::new(&view_of(&layers), &document, &mut cache)
            .expect("frame")
            .tile_block_id(0, 0, 0);
        cache.evict_document("doc");
        assert_eq!(cache.len(), 0);
        let second = GpuDocumentFrame::new(&view_of(&layers), &document, &mut cache)
            .expect("frame")
            .tile_block_id(0, 0, 0);
        assert_eq!(first, second, "a rebuilt preview keeps its upload key");
        assert_eq!(cache.rasters(), 2);
    }

    /// Whether one pixel stays inside the 1/255 contract used by the GPU
    /// differential tests: an alpha step of at most one, and an
    /// alpha-weighted colour step within one plus that alpha fraction.
    fn pixel_within_parity(gpu: [u8; 4], cpu: [u8; 4]) -> bool {
        let da = gpu[3].abs_diff(cpu[3]);
        if da > 1 {
            return false;
        }
        (0..3).all(|channel| {
            let g = f64::from(gpu[channel]) * f64::from(gpu[3]) / 255.0;
            let c = f64::from(cpu[channel]) * f64::from(cpu[3]) / 255.0;
            let tolerance = 1.0 + f64::from(da) * f64::from(gpu[channel].max(cpu[channel])) / 255.0;
            (g - c).abs() <= tolerance
        })
    }

    #[test]
    fn the_parity_contract_allows_one_step_and_rejects_two() {
        assert!(pixel_within_parity([0, 0, 0, 255], [1, 0, 0, 255]));
        assert!(!pixel_within_parity([0, 0, 0, 255], [2, 0, 0, 255]));
        assert!(!pixel_within_parity([0, 0, 0, 100], [0, 0, 0, 102]));
    }

    #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
    #[test]
    fn a_mixed_frame_composites_on_gpu_within_parity_of_the_cpu_compositor() {
        #[cfg(windows)]
        let mut backend = {
            let Some(device) = photrez_gpu::create_test_device() else {
                panic!("no Direct3D device from hardware or WARP");
            };
            photrez_gpu::GpuBackend::new(&device, 1).expect("gpu backend")
        };
        #[cfg(target_os = "linux")]
        let mut backend = {
            let Some((device, queue)) = photrez_gpu::create_test_device() else {
                if std::env::var("CI").is_ok() {
                    panic!("no wgpu device available in CI");
                }
                return;
            };
            photrez_gpu::GpuBackend::new(device, queue, 1).expect("gpu backend")
        };
        #[cfg(target_os = "macos")]
        let mut backend = {
            let Some((device, queue)) = photrez_gpu::create_test_device() else {
                if photrez_gpu::PLATFORM_HAS_GPU_BACKEND && std::env::var("CI").is_ok() {
                    panic!("no Metal device available in CI while macOS GPU default is enabled");
                }
                return;
            };
            photrez_gpu::GpuBackend::new(device, queue, 1).expect("gpu backend")
        };
        backend.set_upload_budget(std::time::Duration::MAX);

        let shape = shape_params();
        let text = text_data("Hi");
        let mut raster = raster_layer("raster");
        raster.width = 64.0;
        raster.height = 64.0;
        let mut text_layer = text_layer("text", text);
        text_layer.transform.x = 8.0;
        text_layer.transform.y = 8.0;
        let layers = [
            Arc::new(text_layer),
            Arc::new(shape_layer("shape", shape)),
            Arc::new(raster),
        ];
        let view = DocumentView {
            id: "doc",
            name: "Doc",
            width: 64.0,
            height: 64.0,
            layers: &layers,
            selection: None,
        };
        let mut document = Document::new();
        let mut pattern = vec![0u8; 64 * 64 * 4];
        for (index, pixel) in pattern.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let x = index as u32 % 64;
            let y = index as u32 / 64;
            *pixel = [
                (x * 4) as u8,
                (y * 4) as u8,
                128,
                if (x + y).is_multiple_of(7) { 160 } else { 255 },
            ];
        }
        document
            .add_layer("raster", 64, 64, pattern)
            .expect("layer");

        let mut cache = ShapeTextCache::new();
        let frame = GpuDocumentFrame::new(&view, &document, &mut cache).expect("mixed frame");
        let viewport = Viewport {
            texture_width: 64,
            texture_height: 64,
            document_width: 64,
            document_height: 64,
            page_x: 0.0,
            page_y: 0.0,
            page_width: 64.0,
            page_height: 64.0,
        };
        let presented = backend.compose(&frame, viewport, None).expect("compose");
        let gpu = backend.read_presented_rgba(&presented).expect("readback");
        let cpu = photrez_core::render::compositor::composite_view_with_font_data(
            view,
            &document,
            Some(crate::INTER),
        )
        .expect("cpu composite");
        assert_eq!((cpu.width, cpu.height), (64, 64));
        assert_eq!(gpu.len(), cpu.pixels.len());
        for (index, (g, c)) in gpu
            .as_chunks::<4>()
            .0
            .iter()
            .zip(cpu.pixels.as_chunks::<4>().0)
            .enumerate()
        {
            assert!(
                pixel_within_parity(*g, *c),
                "pixel {index}: gpu {g:?} vs cpu {c:?}"
            );
        }
    }

    #[test]
    fn visible_zero_opacity_layers_remain_in_frame_for_slider_preview() {
        let mut base = raster_layer("base");
        base.opacity = 0.0;
        let mut child = raster_layer("child");
        child.clipping_mask = Some(true);
        child.opacity = 0.0;

        let layers = [Arc::new(child), Arc::new(base)];
        let view = DocumentView {
            id: "doc-zero-opacity",
            name: "Doc Zero Opacity",
            width: 16.0,
            height: 16.0,
            layers: &layers,
            selection: None,
        };
        let mut document = Document::new();
        document
            .add_layer("base", 16, 16, vec![255; 16 * 16 * 4])
            .expect("base");
        document
            .add_layer("child", 16, 16, vec![255; 16 * 16 * 4])
            .expect("child");

        let mut cache = ShapeTextCache::new();
        let mut frame = GpuDocumentFrame::new(&view, &document, &mut cache).expect("frame");
        let base_idx = frame
            .index_of(Some("base"))
            .expect("zero-opacity base retained");
        let child_idx = frame
            .index_of(Some("child"))
            .expect("zero-opacity clipped child retained");
        assert_eq!(frame.layer(base_idx).opacity, 0);
        assert_eq!(frame.layer(child_idx).opacity, 0);

        frame.override_opacity(base_idx, 0.5);
        frame.override_opacity(child_idx, 0.75);
        assert_eq!(frame.layer(base_idx).opacity, 128);
        assert_eq!(frame.layer(child_idx).opacity, 191);
    }

    #[test]
    fn new_text_draft_above_hidden_base_becomes_clipping_base_for_clipped_child() {
        let bg = raster_layer("bg");
        let mut hidden_base = raster_layer("hidden_base");
        hidden_base.visible = false;
        let mut clipped_child = raster_layer("clipped_child");
        clipped_child.clipping_mask = Some(true);

        // Top-first stack: [clipped_child, hidden_base, bg].
        let layers = [Arc::new(clipped_child), Arc::new(hidden_base), Arc::new(bg)];
        let view = DocumentView {
            id: "doc-text-clip",
            name: "Doc Text Clip",
            width: 64.0,
            height: 64.0,
            layers: &layers,
            selection: None,
        };
        let mut document = Document::new();
        for id in ["bg", "hidden_base", "clipped_child"] {
            document
                .add_layer(id, 64, 64, vec![255; 64 * 64 * 4])
                .expect("layer");
        }

        let mut cache = ShapeTextCache::new();
        let draft_data = text_data("Hi");
        let frame = GpuDocumentFrame::with_new_text_draft(
            &view,
            &document,
            &mut cache,
            NewTextDraft {
                layer_id: "draft_text",
                insert_index: 1,
                doc_x: 8.0,
                doc_y: 8.0,
                data: &draft_data,
            },
        )
        .expect("frame with draft");

        // Paint order (bottom-up): [bg, draft_text, clipped_child].
        assert_eq!(frame.layer_count(), 3);
        assert_eq!(frame.index_of(Some("bg")), Some(0));
        assert_eq!(frame.index_of(Some("draft_text")), Some(1));
        assert_eq!(frame.index_of(Some("clipped_child")), Some(2));
        assert!(!frame.layer(1).clipping_mask);
        assert!(frame.layer(2).clipping_mask);
    }

    #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
    #[test]
    fn a_mixed_masked_and_clipped_frame_matches_cpu_compositor_within_parity() {
        #[cfg(windows)]
        let mut backend = {
            let Some(device) = photrez_gpu::create_test_device() else {
                panic!("no Direct3D device from hardware or WARP");
            };
            photrez_gpu::GpuBackend::new(&device, 1).expect("gpu backend")
        };
        #[cfg(target_os = "linux")]
        let mut backend = {
            let Some((device, queue)) = photrez_gpu::create_test_device() else {
                if std::env::var("CI").is_ok() {
                    panic!("no wgpu device available in CI");
                }
                return;
            };
            photrez_gpu::GpuBackend::new(device, queue, 1).expect("gpu backend")
        };
        #[cfg(target_os = "macos")]
        let mut backend = {
            let Some((device, queue)) = photrez_gpu::create_test_device() else {
                if photrez_gpu::PLATFORM_HAS_GPU_BACKEND && std::env::var("CI").is_ok() {
                    panic!("no Metal device available in CI while macOS GPU default is enabled");
                }
                return;
            };
            photrez_gpu::GpuBackend::new(device, queue, 1).expect("gpu backend")
        };
        backend.set_upload_budget(std::time::Duration::MAX);

        let mut document = Document::new();
        let mut bg_pixels = vec![0u8; 64 * 64 * 4];
        for (index, pixel) in bg_pixels.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let x = index as u32 % 64;
            let y = index as u32 / 64;
            *pixel = [(x * 4) as u8, (y * 4) as u8, 128, 255];
        }
        document
            .add_layer("bg", 64, 64, bg_pixels)
            .expect("seed bg");

        let mut paint_pixels = vec![0u8; 64 * 64 * 4];
        for (index, pixel) in paint_pixels.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let x = index as u32 % 64;
            let y = index as u32 / 64;
            *pixel = [230, (x * 3) as u8, (255 - y * 3) as u8, 240];
        }
        document
            .add_layer("clipped_raster", 64, 64, paint_pixels)
            .expect("seed clipped_raster");

        let mut shape_mask_bytes = vec![255u8; 48 * 48];
        for y in 0..48u32 {
            for x in 0..48u32 {
                shape_mask_bytes[(y * 48 + x) as usize] = if x < 12 {
                    0
                } else {
                    ((x * 5 + y * 3) % 256) as u8
                };
            }
        }
        document
            .add_mask_from_row_major("shape_base", 48, 48, 0, &shape_mask_bytes)
            .expect("seed shape mask");

        let mut text_mask_bytes = vec![255u8; 40 * 40];
        for y in 0..40u32 {
            for x in 0..40u32 {
                text_mask_bytes[(y * 40 + x) as usize] = ((x * 6) % 256) as u8;
            }
        }
        document
            .add_mask_from_row_major("text_top", 40, 40, 255, &text_mask_bytes)
            .expect("seed text mask");

        let mut bg = raster_layer("bg");
        bg.width = 64.0;
        bg.height = 64.0;

        // Shape base layer with painted mask and partial opacity.
        let mut shape_base = shape_layer("shape_base", shape_params());
        shape_base.opacity = 0.8;
        shape_base.transform.x = 6.0;
        shape_base.transform.y = 4.0;
        shape_base.mask = Some(LayerMaskMeta {
            enabled: true,
            inverted: false,
            linked: false,
            default_value: 0,
            width: 48,
            height: 48,
            transform: Transform2D {
                x: 8.0,
                y: 6.0,
                scale_x: 1.0,
                scale_y: 1.0,
                rotation: 10.0,
                flip_h: false,
                flip_v: false,
            },
        });

        // Clipped raster layer over shape_base with Multiply blend.
        let mut clipped_raster = raster_layer("clipped_raster");
        clipped_raster.width = 64.0;
        clipped_raster.height = 64.0;
        clipped_raster.opacity = 0.85;
        clipped_raster.blend_mode = CoreBlendMode::Multiply;
        clipped_raster.clipping_mask = Some(true);

        // Text layer with inverted painted mask.
        let mut text_top = text_layer("text_top", text_data("Hi"));
        text_top.transform.x = 10.0;
        text_top.transform.y = 12.0;
        text_top.mask = Some(LayerMaskMeta {
            enabled: true,
            inverted: true,
            linked: true,
            default_value: 255,
            width: 40,
            height: 40,
            transform: Transform2D {
                x: 10.0,
                y: 12.0,
                scale_x: 1.0,
                scale_y: 1.0,
                rotation: 0.0,
                flip_h: false,
                flip_v: false,
            },
        });

        // Layers are ordered top-first in DocumentView.
        let layers = [
            Arc::new(text_top),
            Arc::new(clipped_raster),
            Arc::new(shape_base),
            Arc::new(bg),
        ];
        let view = DocumentView {
            id: "doc-mask-clip",
            name: "Doc Mask Clip",
            width: 64.0,
            height: 64.0,
            layers: &layers,
            selection: None,
        };

        let mut cache = ShapeTextCache::new();
        let frame = GpuDocumentFrame::new(&view, &document, &mut cache).expect("mixed frame");
        let viewport = Viewport {
            texture_width: 64,
            texture_height: 64,
            document_width: 64,
            document_height: 64,
            page_x: 0.0,
            page_y: 0.0,
            page_width: 64.0,
            page_height: 64.0,
        };
        let presented = backend.compose(&frame, viewport, None).expect("compose");
        let gpu = backend.read_presented_rgba(&presented).expect("readback");
        let cpu = photrez_core::render::compositor::composite_view_with_font_data(
            view,
            &document,
            Some(crate::INTER),
        )
        .expect("cpu composite");
        assert_eq!((cpu.width, cpu.height), (64, 64));
        assert_eq!(gpu.len(), cpu.pixels.len());
        for (index, (g, c)) in gpu
            .as_chunks::<4>()
            .0
            .iter()
            .zip(cpu.pixels.as_chunks::<4>().0)
            .enumerate()
        {
            assert!(
                pixel_within_parity(*g, *c),
                "masked+clipped pixel {index}: gpu {g:?} vs cpu {c:?}"
            );
        }
    }

    #[cfg(any(windows, target_os = "macos"))]
    #[test]
    fn sync_device_generation_clears_failure_and_releases_dynamic_texture() {
        let mut viewport = GpuViewport::new(ViewportMode::Auto);
        let stale_texture =
            gpui_kit::DynamicTexture::new_gpu(size(DevicePixels(16), DevicePixels(16)))
                .expect("dynamic texture");
        viewport.generation = Some(1);
        viewport.failed = true;
        viewport.dynamic_texture = Some(stale_texture);

        viewport.sync_device_generation(1);
        assert!(viewport.failed, "same generation must preserve failed flag");
        assert_eq!(viewport.dynamic_texture, Some(stale_texture));

        viewport.sync_device_generation(2);
        assert!(
            !viewport.failed,
            "new generation must clear failed flag for device-loss recovery"
        );
        assert_eq!(viewport.generation, Some(2));
        assert!(
            viewport.dynamic_texture.is_none(),
            "new generation must drop stale dynamic texture handle"
        );
    }

    #[gpui_kit::test]
    fn dynamic_texture_paints_below_overlay_within_content_mask_and_disjoint_from_layer_tiles(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use gpui_kit::{
            AppContext as _, ContentMask, DynamicTexture, DynamicTextureId,
            LAYER_TILE_TEXTURE_BASE, ParentElement as _, Render, Styled as _, canvas, div, fill,
            point, px, rgb, size,
        };

        struct DynamicTextureView {
            texture: DynamicTexture,
        }

        impl Render for DynamicTextureView {
            fn render(
                &mut self,
                _window: &mut Window,
                _cx: &mut gpui_kit::Context<Self>,
            ) -> impl gpui_kit::IntoElement {
                let texture = self.texture;
                div().size_full().child(
                    canvas(
                        |_, _, _| (),
                        move |_, _, window, _| {
                            let clip_bounds = Bounds {
                                origin: point(px(16.0), px(20.0)),
                                size: size(px(120.0), px(80.0)),
                            };
                            let draw_bounds = Bounds {
                                origin: point(px(10.0), px(10.0)),
                                size: size(px(200.0), px(140.0)),
                            };
                            window.with_content_mask(
                                Some(ContentMask {
                                    bounds: clip_bounds,
                                }),
                                |window| {
                                    window
                                        .paint_dynamic_texture(draw_bounds, texture)
                                        .expect("paint dynamic texture");
                                },
                            );
                            window.paint_quad(fill(
                                Bounds {
                                    origin: point(px(40.0), px(40.0)),
                                    size: size(px(60.0), px(40.0)),
                                },
                                rgb(0x222222),
                            ));
                        },
                    )
                    .size_full(),
                )
            }
        }

        let texture = DynamicTexture::new_gpu(size(DevicePixels(64), DevicePixels(64)))
            .expect("gpu dynamic texture");
        let window = cx.open_window(size(px(320.0), px(240.0)), |_, _| DynamicTextureView {
            texture,
        });
        cx.update_window(window.into(), |_, window, cx| {
            window.refresh();
            let _ = cx;
        })
        .expect("refresh");
        cx.run_until_parked();

        let (sprite_order, overlay_order, texture_id, mask_bounds, scale) = window
            .update(cx, |_, window, _| {
                let scene = window.painted_scene();
                let sprite = scene
                    .polychrome_sprites
                    .iter()
                    .find(|sprite| {
                        DynamicTextureId::from_atlas_texture_id(sprite.tile.texture_id)
                            == Some(texture.id())
                    })
                    .expect("dynamic texture sprite must be painted");
                let overlay = scene
                    .quads
                    .last()
                    .expect("overlay quad must be painted after dynamic texture");
                (
                    sprite.order,
                    overlay.order,
                    sprite.tile.texture_id,
                    sprite.content_mask.bounds,
                    window.scale_factor(),
                )
            })
            .expect("read painted scene");

        assert!(
            texture_id.index < LAYER_TILE_TEXTURE_BASE,
            "dynamic texture id {:#x} must stay disjoint from scroll-layer tile range {:#x}",
            texture_id.index,
            LAYER_TILE_TEXTURE_BASE
        );
        assert!(
            sprite_order < overlay_order,
            "dynamic texture ({sprite_order}) must paint underneath later overlay ({overlay_order})"
        );
        assert_eq!(
            [
                mask_bounds.origin.x.0,
                mask_bounds.origin.y.0,
                mask_bounds.size.width.0,
                mask_bounds.size.height.0,
            ],
            [16.0 * scale, 20.0 * scale, 120.0 * scale, 80.0 * scale],
            "dynamic texture must honor active content_mask clipping"
        );

        texture.remove();
    }
}
