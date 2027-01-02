#![allow(unsafe_code)]
//! Windows Direct3D 11 backend.
//!
//! The device is borrowed from the host window's GPU handle; this module never
//! creates a swapchain and never presents. It renders into its own textures and
//! hands one shader resource view to the caller, which the host composites as
//! an external texture.
//!
//! SAFETY: every `unsafe` block calls a COM or D3D11 entry point with live
//! interface pointers owned by this struct or by the caller for the duration
//! of the call. Buffers passed to `UpdateSubresource` outlive the call because
//! the immediate context copies them synchronously. No raw pointer outlives
//! the block that created it.

use std::collections::HashMap;
use std::ffi::c_void;
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D::Fxc::{D3DCOMPILE_OPTIMIZATION_LEVEL3, D3DCompile};
use windows::Win32::Graphics::Direct3D::{
    D3D_FEATURE_LEVEL, D3D_FEATURE_LEVEL_10_1, D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_CONSTANT_BUFFER, D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE,
    D3D11_BLEND_DESC, D3D11_BOX, D3D11_BUFFER_DESC, D3D11_COLOR_WRITE_ENABLE_ALL,
    D3D11_CPU_ACCESS_WRITE, D3D11_CULL_NONE, D3D11_FILL_SOLID, D3D11_MAP_WRITE_DISCARD,
    D3D11_MAPPED_SUBRESOURCE, D3D11_RASTERIZER_DESC, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT,
    D3D11_USAGE_DYNAMIC, D3D11_VIEWPORT, ID3D11BlendState, ID3D11Buffer, ID3D11Device,
    ID3D11DeviceContext, ID3D11PixelShader, ID3D11RasterizerState, ID3D11RenderTargetView,
    ID3D11ShaderResourceView, ID3D11Texture2D, ID3D11VertexShader,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT_R8_UNORM, DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_FORMAT_R16_UINT, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::core::{Interface, PCSTR};

use crate::clipping::{
    LayerClipPlan, MASK_MODE_NONE, MASK_MODE_SAMPLED, MASK_MODE_UNIFORM, resolve_clip_plan,
    safe_below_cache_active, visible_mask_tiles,
};
use crate::frame::{CropPreview, FrameSource, GpuLayerMask, LayerDesc, Viewport};
use crate::lod::{PRELOAD_LOD, mip_dim, select_lod};
use crate::self_test::{CanaryFixture, canary_viewport, verify_canary_rgba};
use crate::shader_asm::{COMPOSITE_PARAMS_BYTES, Kernel, ShaderProfile, VERTEX_TARGET};
use crate::shader_cache::ShaderCache;
use crate::tile_pool::{Resident, TileKey, TilePool, indirection_map, pool_capacity};

/// Largest viewport texture this backend creates.
pub const MAX_TEXTURE_DIM: u32 = 8192;
/// Indirection slices: one per layer in a frame.
pub const MAX_LAYERS: u32 = 256;
/// Indirection map edge: one entry per LOD 0 tile of a 16K document.
pub const MAX_TILES: u32 = 64;

/// A cold tile may exceed the frame budget up to this cap rather than stay blank.
const COLD_UPLOAD_CAP: Duration = Duration::from_millis(50);
const PREFERRED_MASK_POOL_CAPACITY: u32 = 256;

/// Why a GPU frame was refused.
#[derive(Debug)]
pub enum GpuError {
    DeviceUnavailable,
    TooManyLayers { layers: usize },
    TextureTooLarge { width: u32, height: u32 },
    ShaderCompile(String),
    Direct3D { operation: &'static str, code: i32 },
    SelfTestFailed(String),
    SimulatedFailure,
    NoTextureBudget,
}

impl std::fmt::Display for GpuError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            GpuError::DeviceUnavailable => write!(f, "the window has no GPU device"),
            GpuError::TooManyLayers { layers } => {
                write!(f, "{layers} layers exceed the {MAX_LAYERS}-layer limit")
            }
            GpuError::TextureTooLarge { width, height } => {
                write!(f, "{width}x{height} exceeds {MAX_TEXTURE_DIM} px")
            }
            GpuError::ShaderCompile(message) => write!(f, "shader compile failed: {message}"),
            GpuError::Direct3D { operation, code } => {
                write!(f, "{operation} failed with 0x{code:08X}")
            }
            GpuError::SelfTestFailed(message) => {
                write!(f, "GPU startup self-test failed: {message}")
            }
            GpuError::SimulatedFailure => write!(f, "simulated GPU failure"),
            GpuError::NoTextureBudget => write!(f, "the tile pool has no free slice"),
        }
    }
}

impl std::error::Error for GpuError {}

fn direct3d(operation: &'static str, error: windows::core::Error) -> GpuError {
    GpuError::Direct3D {
        operation,
        code: error.code().0,
    }
}

/// Counters for one composed frame.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FrameStats {
    pub layers: u32,
    pub passes: u32,
    pub tile_uploads: u32,
    pub tile_evictions: u64,
    pub tiles_resident: u32,
    pub mask_tile_uploads: u32,
    pub mask_tiles_resident: u32,
    pub below_cache_hit: bool,
    pub below_cache_stored: bool,
    /// A tile needed an upload that the frame budget skipped.
    pub uploads_deferred: bool,
}

/// The view the host paints, plus the device generation it belongs to.
#[derive(Clone)]
pub struct PresentedTexture {
    #[cfg_attr(not(test), allow(dead_code))]
    texture: ID3D11Texture2D,
    view: ID3D11ShaderResourceView,
    width: u32,
    height: u32,
    generation: u64,
}

#[cfg_attr(not(test), allow(dead_code))]
impl PresentedTexture {
    /// The shader resource view to wrap in the host's GPU handle.
    pub fn view(&self) -> &ID3D11ShaderResourceView {
        &self.view
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    #[cfg(test)]
    fn texture(&self) -> &ID3D11Texture2D {
        &self.texture
    }
}

/// The two ping-pong render targets plus the single-channel clipping base alpha target.
struct Targets {
    width: u32,
    height: u32,
    textures: [ID3D11Texture2D; 2],
    views: [ID3D11RenderTargetView; 2],
    srvs: [ID3D11ShaderResourceView; 2],
    _clip_base_alpha: ID3D11Texture2D,
    clip_base_alpha_rtv: ID3D11RenderTargetView,
    clip_base_alpha_srv: ID3D11ShaderResourceView,
}

struct BelowCache {
    key: Option<u64>,
    width: u32,
    height: u32,
    texture: ID3D11Texture2D,
}

struct MaskDrawParams {
    mode: u32,
    inverted: u32,
    indirection_slice: u32,
    width: f32,
    height: f32,
    default_value: f32,
    uniform_effective: f32,
    transform: [f32; 4],
    rotation: [f32; 4],
}

impl MaskDrawParams {
    fn none() -> Self {
        Self {
            mode: MASK_MODE_NONE,
            inverted: 0,
            indirection_slice: 0,
            width: 0.0,
            height: 0.0,
            default_value: 255.0,
            uniform_effective: 255.0,
            transform: [0.0, 0.0, 1.0, 1.0],
            rotation: [1.0, 0.0, 0.0, 0.0],
        }
    }

    fn uniform(effective: u8) -> Self {
        Self {
            mode: MASK_MODE_UNIFORM,
            uniform_effective: f32::from(effective),
            ..Self::none()
        }
    }

    fn sampled(mask: GpuLayerMask, indirection_slice: u32) -> Self {
        let (sin, cos) = mask.transform.rotation_degrees.to_radians().sin_cos();
        Self {
            mode: MASK_MODE_SAMPLED,
            inverted: u32::from(mask.inverted),
            indirection_slice,
            width: mask.width as f32,
            height: mask.height as f32,
            default_value: f32::from(mask.default_value),
            uniform_effective: f32::from(mask.effective_default()),
            transform: [
                mask.transform.x,
                mask.transform.y,
                mask.transform.scale_x,
                mask.transform.scale_y,
            ],
            rotation: [
                cos,
                sin,
                if mask.transform.flip_h { 1.0 } else { 0.0 },
                if mask.transform.flip_v { 1.0 } else { 0.0 },
            ],
        }
    }
}

/// A 16-byte-aligned constant buffer writer.
struct Packer {
    bytes: Vec<u8>,
}

impl Packer {
    fn with_capacity(capacity: usize) -> Self {
        Self {
            bytes: Vec::with_capacity(capacity),
        }
    }

    fn f32x4(&mut self, values: [f32; 4]) {
        for value in values {
            self.bytes.extend_from_slice(&value.to_le_bytes());
        }
    }

    fn u32x4(&mut self, values: [u32; 4]) {
        for value in values {
            self.bytes.extend_from_slice(&value.to_le_bytes());
        }
    }
}

fn fnv(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// The opt-in GPU viewport backend for one window.
pub struct GpuBackend {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    generation: u64,
    feature_level: D3D_FEATURE_LEVEL,
    capacity: u32,
    mask_capacity: u32,

    tiles: ID3D11Texture2D,
    tiles_view: ID3D11ShaderResourceView,
    indirection: ID3D11Texture2D,
    indirection_view: ID3D11ShaderResourceView,
    indirection_hashes: HashMap<u32, u64>,
    pool: TilePool,
    mask_tiles: ID3D11Texture2D,
    mask_tiles_view: ID3D11ShaderResourceView,
    mask_tiles_allocated: bool,
    mask_indirection: ID3D11Texture2D,
    mask_indirection_view: ID3D11ShaderResourceView,
    mask_indirection_hashes: HashMap<u32, u64>,
    mask_pool: TilePool,
    _dummy_clip_alpha: ID3D11Texture2D,
    dummy_clip_alpha_srv: ID3D11ShaderResourceView,
    /// Last slice proven resident for one tile address; a deferred upload reuses it.
    last_resident: HashMap<(u64, u32, u32, u32), TileKey>,
    /// Dimensions each layer had on its last frame: a resize drops its fallbacks.
    layer_dims: HashMap<u64, (u32, u32)>,
    /// The live Crop preview's inverse transform applied to every fragment.
    crop_preview: CropPreview,

    composite_buffer: ID3D11Buffer,
    vertex_shader: ID3D11VertexShader,
    composite_shader: ID3D11PixelShader,
    clip_base_shader: ID3D11PixelShader,
    rasterizer: ID3D11RasterizerState,
    blend_state: ID3D11BlendState,

    targets: Option<Targets>,
    below: Option<BelowCache>,
    upload_budget: Duration,
    cold_upload_cap: Duration,
    fail_after: Option<u64>,
    frames: u64,
    stats: FrameStats,
}

impl GpuBackend {
    /// Build the backend on the host window's device.
    pub fn new(device: &ID3D11Device, generation: u64) -> Result<Self, GpuError> {
        Self::with_cache(
            device,
            generation,
            ShaderCache::new(ShaderCache::default_root()),
        )
    }

    fn with_cache(
        device: &ID3D11Device,
        generation: u64,
        cache: ShaderCache,
    ) -> Result<Self, GpuError> {
        let context = unsafe { device.GetImmediateContext() }
            .map_err(|error| direct3d("GetImmediateContext", error))?;
        let feature_level = unsafe { device.GetFeatureLevel() };
        let dedicated = dedicated_video_memory(device);
        let capacity = pool_capacity(feature_level.0 <= D3D_FEATURE_LEVEL_10_1.0, dedicated);
        let mask_capacity = capacity.min(PREFERRED_MASK_POOL_CAPACITY);
        let profile = if feature_level.0 <= D3D_FEATURE_LEVEL_10_1.0 {
            ShaderProfile::Ps41
        } else {
            ShaderProfile::Ps50
        };

        let vertex_shader = compile_and_create(&cache, Kernel::Vertex, VERTEX_TARGET, |bytes| {
            create_vertex_shader(device, bytes)
        })?;
        let composite_shader =
            compile_and_create(&cache, Kernel::CompositeTile, profile.target(), |bytes| {
                create_pixel_shader(device, bytes)
            })?;
        let clip_base_shader = compile_and_create(
            &cache,
            Kernel::CompositeClipBase,
            profile.target(),
            |bytes| create_pixel_shader(device, bytes),
        )?;
        let rasterizer = create_rasterizer(device)?;
        let blend_state = create_blend_state(device)?;
        let composite_buffer = create_constant_buffer(device, COMPOSITE_PARAMS_BYTES)?;
        let (tiles, tiles_view) = create_tile_array(device, capacity)?;
        let (indirection, indirection_view) = create_indirection(device)?;
        let (mask_tiles, mask_tiles_view) = create_mask_tile_array(device, 1, 2)?;
        let (mask_indirection, mask_indirection_view) = create_indirection(device)?;
        let (dummy_clip_alpha, dummy_clip_alpha_srv) = create_dummy_r8_texture(device)?;

        let mut backend = Self {
            device: device.clone(),
            context,
            generation,
            feature_level,
            capacity,
            mask_capacity,
            tiles,
            tiles_view,
            indirection,
            indirection_view,
            indirection_hashes: HashMap::new(),
            pool: TilePool::new(capacity),
            mask_tiles,
            mask_tiles_view,
            mask_tiles_allocated: false,
            mask_indirection,
            mask_indirection_view,
            mask_indirection_hashes: HashMap::new(),
            mask_pool: TilePool::new(mask_capacity),
            _dummy_clip_alpha: dummy_clip_alpha,
            dummy_clip_alpha_srv,
            last_resident: HashMap::new(),
            layer_dims: HashMap::new(),
            crop_preview: CropPreview::default(),
            composite_buffer,
            vertex_shader,
            composite_shader,
            clip_base_shader,
            rasterizer,
            blend_state,
            targets: None,
            below: None,
            upload_budget: Duration::from_millis(2),
            cold_upload_cap: COLD_UPLOAD_CAP,
            fail_after: crate::fail_after_from_env(),
            frames: 0,
            stats: FrameStats::default(),
        };
        backend.run_startup_self_test()?;
        Ok(backend)
    }

    fn run_startup_self_test(&mut self) -> Result<(), GpuError> {
        let fixture = CanaryFixture::new();
        let expected = fixture.expected_rgba();
        let saved_fail_after = self.fail_after.take();
        let saved_budget = self.upload_budget;
        self.upload_budget = Duration::MAX;

        let result = (|| -> Result<(), GpuError> {
            let presented = self.compose(&fixture, canary_viewport(), None)?;
            let actual = read_texture(
                &self.device,
                &self.context,
                &presented.texture,
                presented.width,
                presented.height,
            )
            .ok_or_else(|| GpuError::SelfTestFailed("canary readback failed".to_owned()))?;
            verify_canary_rgba(&actual, &expected).map_err(GpuError::SelfTestFailed)
        })();

        // Reset transient state so the startup canary leaves zero residual counters or targets.
        self.fail_after = saved_fail_after;
        self.upload_budget = saved_budget;
        self.frames = 0;
        self.stats = FrameStats::default();
        self.pool.reset();
        self.indirection_hashes.clear();
        self.mask_pool.reset();
        self.mask_indirection_hashes.clear();
        if self.mask_tiles_allocated
            && let Ok((mask_tiles, mask_tiles_view)) = create_mask_tile_array(&self.device, 1, 2)
        {
            self.mask_tiles = mask_tiles;
            self.mask_tiles_view = mask_tiles_view;
            self.mask_tiles_allocated = false;
        }
        self.last_resident.clear();
        self.layer_dims.clear();
        self.targets = None;
        self.below = None;
        result
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn feature_level(&self) -> D3D_FEATURE_LEVEL {
        self.feature_level
    }

    pub fn capacity(&self) -> u32 {
        self.capacity
    }

    pub fn stats(&self) -> FrameStats {
        self.stats
    }

    /// Test and benchmark knob: the number of frames before a simulated
    /// device failure.
    pub fn set_simulated_fail_after(&mut self, frames: Option<u64>) {
        self.fail_after = frames;
    }

    /// Test and benchmark knob for the per-frame upload cap.
    pub fn set_upload_budget(&mut self, budget: Duration) {
        self.upload_budget = budget;
    }

    #[cfg(test)]
    fn set_cold_upload_cap(&mut self, cap: Duration) {
        self.cold_upload_cap = cap;
    }

    /// The live Crop preview applied to the next composed frames.
    pub fn set_crop_preview(&mut self, crop: CropPreview) {
        self.crop_preview = crop;
    }

    /// Forget the fallback slices, as when the active document changes.
    pub fn clear_resident_fallbacks(&mut self) {
        self.last_resident.clear();
    }

    /// Composite one frame. `active_layer` enables the below-layer cache: the
    /// layers under it are reused while their content is unchanged.
    pub fn compose(
        &mut self,
        source: &dyn FrameSource,
        viewport: Viewport,
        active_layer: Option<usize>,
    ) -> Result<PresentedTexture, GpuError> {
        self.frames = self.frames.wrapping_add(1);
        if let Some(limit) = self.fail_after
            && self.frames > limit
        {
            return Err(GpuError::SimulatedFailure);
        }
        let layers = source.layer_count();
        if layers > MAX_LAYERS as usize {
            return Err(GpuError::TooManyLayers { layers });
        }
        if viewport.texture_width == 0
            || viewport.texture_height == 0
            || viewport.texture_width > MAX_TEXTURE_DIM
            || viewport.texture_height > MAX_TEXTURE_DIM
        {
            return Err(GpuError::TextureTooLarge {
                width: viewport.texture_width,
                height: viewport.texture_height,
            });
        }
        let lod = select_lod(viewport.scale());
        // A layer whose dimensions changed cannot reuse slices from the old size.
        for index in 0..layers {
            let layer = source.layer(index);
            let dims = (layer.width, layer.height);
            let previous = self.layer_dims.insert(layer.uid, dims);
            if previous.is_some_and(|previous| previous != dims) {
                self.last_resident.retain(|(uid, ..), _| *uid != layer.uid);
            }
        }
        self.ensure_targets(viewport.texture_width, viewport.texture_height)?;
        self.stats = FrameStats::default();
        let start = Instant::now();

        // Coarse mip first: a pan or zoom has bytes before the fine levels
        // stream in, and the cost is bounded by the frame budget.
        self.preload(source, lod, viewport, start);

        let clip_plan = resolve_clip_plan(source);
        let requested_active = active_layer.unwrap_or(layers).min(layers);
        let active = safe_below_cache_active(&clip_plan, requested_active);
        let below_key = (active > 0).then(|| self.below_cache_key(source, viewport, lod, active));

        let mut read = 0usize;
        let mut write = 1usize;
        let mut start_layer = 0usize;
        self.stats.below_cache_hit = false;
        self.stats.below_cache_stored = false;
        if active > 0 {
            let hit = match (&self.below, below_key) {
                (Some(cache), Some(key)) if cache.key == Some(key) => {
                    let targets = self.targets.as_ref().ok_or(GpuError::DeviceUnavailable)?;
                    unsafe {
                        self.context
                            .CopyResource(&targets.textures[read], &cache.texture);
                    }
                    true
                }
                _ => false,
            };
            if hit {
                start_layer = active;
                self.stats.below_cache_hit = true;
            } else if let Some(cache) = &mut self.below {
                cache.key = None;
            }
        }
        if start_layer == 0 {
            self.clear_target(read);
        }
        let prior_rasterizer = unsafe { self.context.RSGetState() }.ok();
        let mut draw_error = None;
        let mut clip_base_has_alpha = false;
        for (index, layer_plan) in clip_plan.iter().enumerate().skip(start_layer) {
            if !layer_plan.clipped_to_base {
                clip_base_has_alpha = false;
            }
            if !layer_plan.skip && (!layer_plan.clipped_to_base || clip_base_has_alpha) {
                let layer = source.layer(index);
                match self.draw_layer(
                    source,
                    index,
                    &layer,
                    *layer_plan,
                    viewport,
                    lod,
                    read,
                    write,
                    start,
                ) {
                    // Only a pass that wrote its target becomes the new composite.
                    Ok(true) => {
                        read = write;
                        write = 1 - write;
                        if layer_plan.record_base_alpha {
                            clip_base_has_alpha = true;
                        }
                    }
                    Ok(false) => {
                        if layer_plan.record_base_alpha {
                            clip_base_has_alpha = false;
                        }
                    }
                    Err(error) => {
                        draw_error = Some(error);
                        break;
                    }
                }
            }
            self.stats.layers += 1;
            // A deferred frame has not finished the layers below: caching it
            // would replay a partial composite on the next frame.
            if active > 0 && index + 1 == active && !self.stats.uploads_deferred {
                self.store_below(read, below_key);
            }
        }
        self.stats.tiles_resident = self.pool.len() as u32;
        self.stats.tile_evictions = self.pool.evictions();
        self.stats.mask_tiles_resident = self.mask_pool.len() as u32;
        self.prune_last_resident();

        // Leave no view or target bound: the host renderer reuses this
        // immediate context for its own passes. This runs on the error path
        // too, so a failed pass cannot leak state into the host renderer.
        unsafe {
            let none: [Option<ID3D11ShaderResourceView>; 6] = [None, None, None, None, None, None];
            self.context.PSSetShaderResources(0, Some(&none));
            self.context.OMSetRenderTargets(None, None);
            self.context.RSSetState(prior_rasterizer.as_ref());
        }
        if let Some(error) = draw_error {
            return Err(error);
        }

        let targets = self.targets.as_ref().ok_or(GpuError::DeviceUnavailable)?;
        Ok(PresentedTexture {
            texture: targets.textures[read].clone(),
            view: targets.srvs[read].clone(),
            width: targets.width,
            height: targets.height,
            generation: self.generation,
        })
    }

    fn preload(
        &mut self,
        source: &dyn FrameSource,
        active_lod: u32,
        viewport: Viewport,
        start: Instant,
    ) {
        // The coarse pool is only sampled at its own LOD; warming it at a
        // finer LOD pays mip builds the draw never reads.
        if active_lod == 0 || active_lod != PRELOAD_LOD {
            return;
        }
        for index in 0..source.layer_count() {
            let layer = source.layer(index);
            let Some((tx0, ty0, tx1, ty1)) =
                visible_tiles(&viewport, &layer, PRELOAD_LOD, self.crop_preview)
            else {
                continue;
            };
            for ty in ty0..ty1 {
                for tx in tx0..tx1 {
                    if start.elapsed() >= self.upload_budget {
                        return;
                    }
                    self.stream_coarse_tile(source, index, &layer, PRELOAD_LOD, tx, ty, start);
                }
            }
        }
    }

    /// Upload one coarse tile if it is not resident, returning its slice.
    /// Resident tiles return before the budget check, so a spent budget only
    /// defers new bytes, never hides tiles already in the pool.
    #[allow(clippy::too_many_arguments)] // tile address plus the frame clock
    fn stream_coarse_tile(
        &mut self,
        source: &dyn FrameSource,
        index: usize,
        layer: &LayerDesc,
        lod: u32,
        tx: u32,
        ty: u32,
        start: Instant,
    ) -> Option<u32> {
        let hash = crate::mips::coarse_hash(source, index, layer, lod, tx, ty);
        let key = TileKey {
            layer: layer.uid,
            block: hash,
            lod,
            tx,
            ty,
        };
        let address = (layer.uid, lod, tx, ty);
        if let Some(slice) = self.pool.get(&key) {
            self.last_resident.insert(address, key);
            return Some(slice);
        }
        // A blank coarse tile needs no upload, so it is not deferred work.
        if !crate::mips::coarse_has_blocks(source, index, layer, lod, tx, ty) {
            self.last_resident.remove(&address);
            return None;
        }
        let complete_upload = source.layer_requires_complete_upload(index);
        let last_resident = self.last_resident_slice(address);
        if !complete_upload && start.elapsed() >= self.upload_budget && last_resident.is_some() {
            self.stats.uploads_deferred = true;
            self.touch_last_resident(address);
            return last_resident;
        }
        let deadline = if complete_upload {
            None
        } else {
            // A cold tile has no fallback; finishing beats writing a blank marker.
            let budget = if last_resident.is_some() {
                self.upload_budget
            } else {
                self.upload_budget.max(self.cold_upload_cap)
            };
            start.checked_add(budget)
        };
        let tile = crate::mips::assemble(source, index, layer, lod, tx, ty, deadline)?;
        if !tile.complete {
            // The gather stopped at the deadline; its built mips resume next frame.
            self.stats.uploads_deferred = true;
            if last_resident.is_some() {
                self.touch_last_resident(address);
                return last_resident;
            }
            return None;
        }
        // A blank tile takes no slice: an entry with no bytes would alias
        // whatever the slice held before.
        if !tile.has_content {
            self.last_resident.remove(&address);
            return None;
        }
        let slice = match self.pool.acquire(key)? {
            Resident::Hit(slice) => slice,
            Resident::Upload(slice) => {
                let pitch = tile.width * 4;
                let depth = pitch * tile.height;
                let subresource = subresource_index(0, slice, 1);
                // Clipped edge tiles are smaller than the 256x256 slice; the
                // box tells the context how much of the source is valid.
                let region = D3D11_BOX {
                    left: 0,
                    top: 0,
                    front: 0,
                    right: tile.width,
                    bottom: tile.height,
                    back: 1,
                };
                unsafe {
                    self.context.UpdateSubresource(
                        &self.tiles,
                        subresource,
                        Some(&region),
                        tile.pixels.as_ptr() as *const c_void,
                        pitch,
                        depth,
                    );
                }
                self.stats.tile_uploads += 1;
                slice
            }
        };
        self.last_resident.insert(address, key);
        Some(slice)
    }

    /// The last resident slice for one tile address, validated without touching recency.
    fn last_resident_slice(&mut self, address: (u64, u32, u32, u32)) -> Option<u32> {
        let key = *self.last_resident.get(&address)?;
        match self.pool.peek(&key) {
            Some(slice) => Some(slice),
            None => {
                self.last_resident.remove(&address);
                None
            }
        }
    }

    /// Keep a returned fallback slice recent so a later upload cannot evict it.
    fn touch_last_resident(&mut self, address: (u64, u32, u32, u32)) {
        if let Some(key) = self.last_resident.get(&address).copied() {
            let _ = self.pool.get(&key);
        }
    }

    /// Bound the fallback map: drop addresses whose block left the pool.
    fn prune_last_resident(&mut self) {
        if self.last_resident.len() <= self.pool.capacity() as usize * 2 {
            return;
        }
        let pool = &self.pool;
        self.last_resident.retain(|_, key| pool.contains(key));
    }

    /// Draw one layer, returning whether the pass wrote its target.
    #[allow(clippy::too_many_arguments)] // pass geometry, clip plan, and both ping-pong targets
    fn draw_layer(
        &mut self,
        source: &dyn FrameSource,
        index: usize,
        layer: &LayerDesc,
        layer_plan: LayerClipPlan,
        viewport: Viewport,
        lod: u32,
        read: usize,
        write: usize,
        start: Instant,
    ) -> Result<bool, GpuError> {
        let lod = effective_layer_lod(layer, lod);
        let coarse_x = mip_dim(layer.width, lod).div_ceil(256);
        let coarse_y = mip_dim(layer.height, lod).div_ceil(256);
        if coarse_x > MAX_TILES || coarse_y > MAX_TILES {
            return Err(GpuError::TextureTooLarge {
                width: layer.width,
                height: layer.height,
            });
        }
        let Some((tx0, ty0, tx1, ty1)) = visible_tiles(&viewport, layer, lod, self.crop_preview)
        else {
            self.upload_indirection(
                index as u32,
                &indirection_map(coarse_x, coarse_y, |_, _| None),
                coarse_x,
                coarse_y,
            )?;
            return Ok(false);
        };
        // Every visible tile needs its own slice until the draw reads them; a
        // pool smaller than that would evict a slice this pass still maps.
        let needed = u64::from(tx1 - tx0) * u64::from(ty1 - ty0);
        if needed > u64::from(self.pool.capacity()) {
            return Err(GpuError::NoTextureBudget);
        }
        let mut resident: HashMap<(u32, u32), u32> = HashMap::new();
        for ty in ty0..ty1 {
            for tx in tx0..tx1 {
                if let Some(slice) =
                    self.stream_coarse_tile(source, index, layer, lod, tx, ty, start)
                {
                    resident.insert((tx, ty), slice);
                }
            }
        }
        let map = indirection_map(coarse_x, coarse_y, |tx, ty| {
            resident.get(&(tx, ty)).copied()
        });
        self.upload_indirection(index as u32, &map, coarse_x, coarse_y)?;

        let mask_params = self.prepare_layer_mask(source, index, layer, viewport)?;

        let mut packer = Packer::with_capacity(COMPOSITE_PARAMS_BYTES as usize);
        packer.f32x4([
            viewport.texture_width as f32,
            viewport.texture_height as f32,
            viewport.document_width as f32,
            viewport.document_height as f32,
        ]);
        packer.f32x4([
            viewport.page_x,
            viewport.page_y,
            viewport.page_width,
            viewport.page_height,
        ]);
        packer.f32x4([
            layer.width as f32,
            layer.height as f32,
            layer.opacity as f32,
            lod as f32,
        ]);
        packer.f32x4([
            layer.transform.x,
            layer.transform.y,
            layer.transform.scale_x,
            layer.transform.scale_y,
        ]);
        packer.f32x4([
            layer.transform.rotation_degrees.to_radians().cos(),
            layer.transform.rotation_degrees.to_radians().sin(),
            if layer.transform.flip_h { 1.0 } else { 0.0 },
            if layer.transform.flip_v { 1.0 } else { 0.0 },
        ]);
        packer.f32x4([
            layer.adjustment.brightness,
            layer.adjustment.contrast,
            layer.adjustment.saturation,
            0.0,
        ]);
        packer.u32x4([layer.blend.index(), index as u32, 0, 0]);
        packer.f32x4([
            self.crop_preview.offset_x,
            self.crop_preview.offset_y,
            self.crop_preview.cos,
            self.crop_preview.sin,
        ]);
        packer.f32x4([
            self.crop_preview.pivot_x,
            self.crop_preview.pivot_y,
            if self.crop_preview.has_pivot {
                1.0
            } else {
                0.0
            },
            0.0,
        ]);
        packer.f32x4([
            mask_params.width,
            mask_params.height,
            mask_params.default_value,
            mask_params.uniform_effective,
        ]);
        packer.f32x4(mask_params.transform);
        packer.f32x4(mask_params.rotation);
        packer.u32x4([
            mask_params.mode,
            mask_params.inverted,
            mask_params.indirection_slice,
            u32::from(layer_plan.clipped_to_base),
        ]);
        self.write_constant(&self.composite_buffer, &packer.bytes)?;

        let targets = self.targets.as_ref().ok_or(GpuError::DeviceUnavailable)?;
        self.set_viewport(targets.width, targets.height);
        unsafe {
            // Unbind SRVs before switching render targets so clip_base_alpha has no read/write hazard.
            let none: [Option<ID3D11ShaderResourceView>; 6] = [None, None, None, None, None, None];
            self.context.PSSetShaderResources(0, Some(&none));
            if layer_plan.record_base_alpha {
                self.context
                    .ClearRenderTargetView(&targets.clip_base_alpha_rtv, &[0.0, 0.0, 0.0, 0.0]);
                self.context.OMSetRenderTargets(
                    Some(&[
                        Some(targets.views[write].clone()),
                        Some(targets.clip_base_alpha_rtv.clone()),
                    ]),
                    None,
                );
                self.context.PSSetShader(&self.clip_base_shader, None);
            } else {
                self.context
                    .OMSetRenderTargets(Some(&[Some(targets.views[write].clone())]), None);
                self.context.PSSetShader(&self.composite_shader, None);
            }
            self.context
                .OMSetBlendState(&self.blend_state, None, 0xffff_ffff);
            self.context
                .IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            self.context.VSSetShader(&self.vertex_shader, None);
            self.context
                .PSSetConstantBuffers(0, Some(&[Some(self.composite_buffer.clone())]));
            let clip_srv = if layer_plan.record_base_alpha {
                self.dummy_clip_alpha_srv.clone()
            } else {
                targets.clip_base_alpha_srv.clone()
            };
            self.context.PSSetShaderResources(
                0,
                Some(&[
                    Some(self.tiles_view.clone()),
                    Some(self.indirection_view.clone()),
                    Some(targets.srvs[read].clone()),
                    Some(self.mask_tiles_view.clone()),
                    Some(self.mask_indirection_view.clone()),
                    Some(clip_srv),
                ]),
            );
            self.context.Draw(3, 0);
        }
        self.stats.passes += 1;
        Ok(true)
    }

    fn ensure_mask_pool(&mut self) -> Result<(), GpuError> {
        if self.mask_tiles_allocated {
            return Ok(());
        }
        let (mask_tiles, mask_tiles_view) =
            create_mask_tile_array(&self.device, 256, self.mask_capacity)?;
        self.mask_tiles = mask_tiles;
        self.mask_tiles_view = mask_tiles_view;
        self.mask_tiles_allocated = true;
        Ok(())
    }

    fn prepare_layer_mask(
        &mut self,
        source: &dyn FrameSource,
        index: usize,
        layer: &LayerDesc,
        viewport: Viewport,
    ) -> Result<MaskDrawParams, GpuError> {
        let Some(mask) = layer.mask else {
            return Ok(MaskDrawParams::none());
        };
        if mask.is_identity() {
            return Ok(MaskDrawParams::none());
        }
        if mask.is_uniform {
            return Ok(MaskDrawParams::uniform(mask.effective_default()));
        }
        let tiles_x = mask.width.div_ceil(256);
        let tiles_y = mask.height.div_ceil(256);
        if tiles_x > MAX_TILES || tiles_y > MAX_TILES {
            return Err(GpuError::TextureTooLarge {
                width: mask.width,
                height: mask.height,
            });
        }
        let Some((tx0, ty0, tx1, ty1)) = visible_mask_tiles(&viewport, &mask, self.crop_preview)
        else {
            return Ok(MaskDrawParams::uniform(mask.effective_default()));
        };
        let mut needed = Vec::new();
        for ty in ty0..ty1 {
            for tx in tx0..tx1 {
                if let Some(block_id) = source.mask_tile_block_id(index, tx, ty) {
                    needed.push((tx, ty, block_id));
                }
            }
        }
        if needed.is_empty() {
            return Ok(MaskDrawParams::uniform(mask.effective_default()));
        }
        if needed.len() as u64 > u64::from(self.mask_pool.capacity()) {
            return Err(GpuError::NoTextureBudget);
        }
        self.ensure_mask_pool()?;
        let mut resident: HashMap<(u32, u32), u32> = HashMap::with_capacity(needed.len());
        for (tx, ty, block_id) in needed {
            let key = TileKey {
                layer: layer.uid,
                block: block_id,
                lod: 0,
                tx,
                ty,
            };
            let Some(entry) = self.mask_pool.acquire(key) else {
                return Err(GpuError::NoTextureBudget);
            };
            let slice = match entry {
                Resident::Hit(slice) => slice,
                Resident::Upload(slice) => {
                    let Some(tile) = source.mask_tile(index, tx, ty) else {
                        continue;
                    };
                    if tile.width == 0
                        || tile.height == 0
                        || tile.pixels.len() < (tile.width * tile.height) as usize
                    {
                        continue;
                    }
                    let subresource = subresource_index(0, slice, 1);
                    let destination = D3D11_BOX {
                        left: 0,
                        top: 0,
                        front: 0,
                        right: tile.width,
                        bottom: tile.height,
                        back: 1,
                    };
                    unsafe {
                        self.context.UpdateSubresource(
                            &self.mask_tiles,
                            subresource,
                            Some(&destination),
                            tile.pixels.as_ptr() as *const c_void,
                            tile.width,
                            tile.width * tile.height,
                        );
                    }
                    self.stats.mask_tile_uploads += 1;
                    slice
                }
            };
            resident.insert((tx, ty), slice);
        }
        let map = indirection_map(tiles_x, tiles_y, |tx, ty| resident.get(&(tx, ty)).copied());
        self.upload_mask_indirection(index as u32, &map, tiles_x, tiles_y)?;
        Ok(MaskDrawParams::sampled(mask, index as u32))
    }

    fn upload_indirection(
        &mut self,
        layer: u32,
        map: &[u16],
        tiles_x: u32,
        tiles_y: u32,
    ) -> Result<(), GpuError> {
        // The texture is MAX_TILES wide at every layer size, so each map row
        // starts at MAX_TILES, not at tiles_x.
        let mut padded = vec![0xFFFFu16; (MAX_TILES * MAX_TILES) as usize];
        for ty in 0..tiles_y.min(MAX_TILES) {
            for tx in 0..tiles_x.min(MAX_TILES) {
                let from = (ty * tiles_x + tx) as usize;
                let to = (ty * MAX_TILES + tx) as usize;
                if let (Some(value), Some(slot)) = (map.get(from), padded.get_mut(to)) {
                    *slot = *value;
                }
            }
        }
        let bytes: Vec<u8> = padded
            .iter()
            .flat_map(|value| value.to_le_bytes())
            .collect();
        let hash = fnv(&bytes);
        if self.indirection_hashes.get(&layer) == Some(&hash) {
            return Ok(());
        }
        let subresource = subresource_index(0, layer, 1);
        unsafe {
            self.context.UpdateSubresource(
                &self.indirection,
                subresource,
                None,
                bytes.as_ptr() as *const c_void,
                MAX_TILES * 2,
                MAX_TILES * MAX_TILES * 2,
            );
        }
        self.indirection_hashes.insert(layer, hash);
        Ok(())
    }

    fn upload_mask_indirection(
        &mut self,
        layer: u32,
        map: &[u16],
        tiles_x: u32,
        tiles_y: u32,
    ) -> Result<(), GpuError> {
        let mut padded = vec![0xFFFFu16; (MAX_TILES * MAX_TILES) as usize];
        for ty in 0..tiles_y.min(MAX_TILES) {
            for tx in 0..tiles_x.min(MAX_TILES) {
                let from = (ty * tiles_x + tx) as usize;
                let to = (ty * MAX_TILES + tx) as usize;
                if let (Some(value), Some(slot)) = (map.get(from), padded.get_mut(to)) {
                    *slot = *value;
                }
            }
        }
        let bytes: Vec<u8> = padded
            .iter()
            .flat_map(|value| value.to_le_bytes())
            .collect();
        let hash = fnv(&bytes);
        if self.mask_indirection_hashes.get(&layer) == Some(&hash) {
            return Ok(());
        }
        let subresource = subresource_index(0, layer, 1);
        unsafe {
            self.context.UpdateSubresource(
                &self.mask_indirection,
                subresource,
                None,
                bytes.as_ptr() as *const c_void,
                MAX_TILES * 2,
                MAX_TILES * MAX_TILES * 2,
            );
        }
        self.mask_indirection_hashes.insert(layer, hash);
        Ok(())
    }

    fn below_cache_key(
        &self,
        source: &dyn FrameSource,
        viewport: Viewport,
        lod: u32,
        active: usize,
    ) -> u64 {
        let mut bytes = Vec::with_capacity(64 + active * 64);
        bytes.extend_from_slice(&viewport.texture_width.to_le_bytes());
        bytes.extend_from_slice(&viewport.texture_height.to_le_bytes());
        bytes.extend_from_slice(&viewport.document_width.to_le_bytes());
        bytes.extend_from_slice(&viewport.document_height.to_le_bytes());
        bytes.extend_from_slice(&viewport.page_x.to_bits().to_le_bytes());
        bytes.extend_from_slice(&viewport.page_y.to_bits().to_le_bytes());
        bytes.extend_from_slice(&viewport.page_width.to_bits().to_le_bytes());
        bytes.extend_from_slice(&viewport.page_height.to_bits().to_le_bytes());
        for value in [
            self.crop_preview.offset_x,
            self.crop_preview.offset_y,
            self.crop_preview.cos,
            self.crop_preview.sin,
            self.crop_preview.pivot_x,
            self.crop_preview.pivot_y,
        ] {
            bytes.extend_from_slice(&value.to_bits().to_le_bytes());
        }
        bytes.push(u8::from(self.crop_preview.has_pivot));
        for index in 0..active {
            let layer = source.layer(index);
            let layer_lod = effective_layer_lod(&layer, lod);
            bytes.extend_from_slice(&layer_lod.to_le_bytes());
            bytes.extend_from_slice(&layer.uid.to_le_bytes());
            bytes.extend_from_slice(&layer.width.to_le_bytes());
            bytes.extend_from_slice(&layer.height.to_le_bytes());
            bytes.push(layer.opacity);
            bytes.push(u8::from(layer.visible));
            bytes.push(u8::from(layer.clipping_mask));
            bytes.extend_from_slice(&layer.blend.index().to_le_bytes());
            bytes.extend_from_slice(&layer.adjustment.brightness.to_bits().to_le_bytes());
            bytes.extend_from_slice(&layer.adjustment.contrast.to_bits().to_le_bytes());
            bytes.extend_from_slice(&layer.adjustment.saturation.to_bits().to_le_bytes());
            bytes.extend_from_slice(&layer.transform.x.to_bits().to_le_bytes());
            bytes.extend_from_slice(&layer.transform.y.to_bits().to_le_bytes());
            bytes.extend_from_slice(&layer.transform.scale_x.to_bits().to_le_bytes());
            bytes.extend_from_slice(&layer.transform.scale_y.to_bits().to_le_bytes());
            bytes.extend_from_slice(&layer.transform.rotation_degrees.to_bits().to_le_bytes());
            bytes.push(u8::from(layer.transform.flip_h));
            bytes.push(u8::from(layer.transform.flip_v));
            if let Some(mask) = layer.mask {
                bytes.push(1);
                bytes.push(u8::from(mask.enabled));
                bytes.push(u8::from(mask.inverted));
                bytes.push(mask.default_value);
                bytes.push(u8::from(mask.is_uniform));
                bytes.extend_from_slice(&mask.width.to_le_bytes());
                bytes.extend_from_slice(&mask.height.to_le_bytes());
                bytes.extend_from_slice(&mask.transform.x.to_bits().to_le_bytes());
                bytes.extend_from_slice(&mask.transform.y.to_bits().to_le_bytes());
                bytes.extend_from_slice(&mask.transform.scale_x.to_bits().to_le_bytes());
                bytes.extend_from_slice(&mask.transform.scale_y.to_bits().to_le_bytes());
                bytes.extend_from_slice(&mask.transform.rotation_degrees.to_bits().to_le_bytes());
                bytes.push(u8::from(mask.transform.flip_h));
                bytes.push(u8::from(mask.transform.flip_v));
                if mask.enabled
                    && !mask.is_uniform
                    && let Some((tx0, ty0, tx1, ty1)) =
                        visible_mask_tiles(&viewport, &mask, self.crop_preview)
                {
                    for ty in ty0..ty1 {
                        for tx in tx0..tx1 {
                            bytes.extend_from_slice(
                                &source
                                    .mask_tile_block_id(index, tx, ty)
                                    .unwrap_or(0)
                                    .to_le_bytes(),
                            );
                        }
                    }
                }
            } else {
                bytes.push(0);
            }
            if let Some((tx0, ty0, tx1, ty1)) =
                visible_tiles(&viewport, &layer, layer_lod, self.crop_preview)
            {
                for ty in ty0..ty1 {
                    for tx in tx0..tx1 {
                        bytes.extend_from_slice(
                            &crate::mips::coarse_hash(source, index, &layer, layer_lod, tx, ty)
                                .to_le_bytes(),
                        );
                    }
                }
            }
        }
        fnv(&bytes)
    }

    fn store_below(&mut self, read: usize, key: Option<u64>) {
        let Some(key) = key else {
            return;
        };
        let Some(targets) = self.targets.as_ref() else {
            return;
        };
        if let Some(cache) = &mut self.below
            && cache.width == targets.width
            && cache.height == targets.height
        {
            unsafe {
                self.context
                    .CopyResource(&cache.texture, &targets.textures[read]);
            }
            cache.key = Some(key);
            self.stats.below_cache_stored = true;
            return;
        }
        let desc = D3D11_TEXTURE2D_DESC {
            Width: targets.width,
            Height: targets.height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_R8G8B8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32 | D3D11_BIND_SHADER_RESOURCE.0 as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let mut texture = None;
        if unsafe { self.device.CreateTexture2D(&desc, None, Some(&mut texture)) }.is_err() {
            return;
        }
        let Some(texture) = texture else {
            return;
        };
        unsafe {
            self.context.CopyResource(&texture, &targets.textures[read]);
        }
        self.below = Some(BelowCache {
            key: Some(key),
            width: targets.width,
            height: targets.height,
            texture,
        });
        self.stats.below_cache_stored = true;
    }

    fn ensure_targets(&mut self, width: u32, height: u32) -> Result<(), GpuError> {
        if let Some(targets) = &self.targets
            && targets.width == width
            && targets.height == height
        {
            return Ok(());
        }
        // COM refcounts on PresentedTexture keep in-flight targets alive.
        self.targets = None;
        // A new target size invalidates the below-layer cache.
        self.below = None;
        let mut textures = Vec::with_capacity(2);
        let mut views = Vec::with_capacity(2);
        let mut srvs = Vec::with_capacity(2);
        for _ in 0..2 {
            let desc = D3D11_TEXTURE2D_DESC {
                Width: width,
                Height: height,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32 | D3D11_BIND_SHADER_RESOURCE.0 as u32,
                CPUAccessFlags: 0,
                MiscFlags: 0,
            };
            let mut texture = None;
            unsafe { self.device.CreateTexture2D(&desc, None, Some(&mut texture)) }
                .map_err(|error| direct3d("CreateTexture2D", error))?;
            let texture: ID3D11Texture2D = texture.ok_or(GpuError::DeviceUnavailable)?;
            let mut view = None;
            unsafe {
                self.device
                    .CreateRenderTargetView(&texture, None, Some(&mut view))
            }
            .map_err(|error| direct3d("CreateRenderTargetView", error))?;
            let mut srv = None;
            unsafe {
                self.device
                    .CreateShaderResourceView(&texture, None, Some(&mut srv))
            }
            .map_err(|error| direct3d("CreateShaderResourceView", error))?;
            textures.push(texture);
            views.push(view.ok_or(GpuError::DeviceUnavailable)?);
            srvs.push(srv.ok_or(GpuError::DeviceUnavailable)?);
        }
        let clip_desc = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_R8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32 | D3D11_BIND_SHADER_RESOURCE.0 as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let mut clip_base_alpha = None;
        unsafe {
            self.device
                .CreateTexture2D(&clip_desc, None, Some(&mut clip_base_alpha))
        }
        .map_err(|error| direct3d("CreateTexture2D", error))?;
        let clip_base_alpha: ID3D11Texture2D =
            clip_base_alpha.ok_or(GpuError::DeviceUnavailable)?;
        let mut clip_base_alpha_rtv = None;
        unsafe {
            self.device.CreateRenderTargetView(
                &clip_base_alpha,
                None,
                Some(&mut clip_base_alpha_rtv),
            )
        }
        .map_err(|error| direct3d("CreateRenderTargetView", error))?;
        let mut clip_base_alpha_srv = None;
        unsafe {
            self.device.CreateShaderResourceView(
                &clip_base_alpha,
                None,
                Some(&mut clip_base_alpha_srv),
            )
        }
        .map_err(|error| direct3d("CreateShaderResourceView", error))?;
        let [t0, t1]: [ID3D11Texture2D; 2] = textures
            .try_into()
            .map_err(|_| GpuError::DeviceUnavailable)?;
        let [v0, v1]: [ID3D11RenderTargetView; 2] =
            views.try_into().map_err(|_| GpuError::DeviceUnavailable)?;
        let [s0, s1]: [ID3D11ShaderResourceView; 2] =
            srvs.try_into().map_err(|_| GpuError::DeviceUnavailable)?;
        self.targets = Some(Targets {
            width,
            height,
            textures: [t0, t1],
            views: [v0, v1],
            srvs: [s0, s1],
            _clip_base_alpha: clip_base_alpha,
            clip_base_alpha_rtv: clip_base_alpha_rtv.ok_or(GpuError::DeviceUnavailable)?,
            clip_base_alpha_srv: clip_base_alpha_srv.ok_or(GpuError::DeviceUnavailable)?,
        });
        Ok(())
    }

    fn clear_target(&mut self, index: usize) {
        let Some(targets) = self.targets.as_ref() else {
            return;
        };
        unsafe {
            self.context
                .ClearRenderTargetView(&targets.views[index], &[0.0, 0.0, 0.0, 0.0]);
        }
    }

    fn set_viewport(&self, width: u32, height: u32) {
        let viewport = D3D11_VIEWPORT {
            TopLeftX: 0.0,
            TopLeftY: 0.0,
            Width: width as f32,
            Height: height as f32,
            MinDepth: 0.0,
            MaxDepth: 1.0,
        };
        unsafe {
            self.context.RSSetViewports(Some(&[viewport]));
            self.context.RSSetState(&self.rasterizer);
        }
    }

    fn write_constant(&self, buffer: &ID3D11Buffer, bytes: &[u8]) -> Result<(), GpuError> {
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        unsafe {
            self.context
                .Map(buffer, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut mapped))
        }
        .map_err(|error| direct3d("Map", error))?;
        unsafe {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), mapped.pData as *mut u8, bytes.len());
            self.context.Unmap(buffer, 0);
        }
        Ok(())
    }
}

/// The display LOD one layer samples: follows the viewport LOD for all layers.
fn effective_layer_lod(_layer: &LayerDesc, viewport_lod: u32) -> u32 {
    viewport_lod
}

/// The LOD 0 tile range the viewport can sample from one layer, or `None`
/// when the layer is invisible or degenerate.
///
/// Tile coordinates are shared by every mip level, so one range serves the
/// upload pass, the preload pass and the below-layer cache key.
fn visible_tiles(
    viewport: &Viewport,
    layer: &LayerDesc,
    lod: u32,
    crop: CropPreview,
) -> Option<(u32, u32, u32, u32)> {
    if viewport.page_width <= 0.0
        || viewport.page_height <= 0.0
        || layer.width == 0
        || layer.height == 0
    {
        return None;
    }
    let (sx, sy) = layer.transform.signed_scale();
    if sx == 0.0 || sy == 0.0 {
        return None;
    }
    let mut doc_left = f32::INFINITY;
    let mut doc_top = f32::INFINITY;
    let mut doc_right = f32::NEG_INFINITY;
    let mut doc_bottom = f32::NEG_INFINITY;
    for (px, py) in [
        (0.0, 0.0),
        (viewport.texture_width as f32, 0.0),
        (0.0, viewport.texture_height as f32),
        (
            viewport.texture_width as f32,
            viewport.texture_height as f32,
        ),
    ] {
        let (x, y) = viewport.texture_to_document(px, py);
        let (x, y) = crop.inverse(x, y);
        doc_left = doc_left.min(x);
        doc_top = doc_top.min(y);
        doc_right = doc_right.max(x);
        doc_bottom = doc_bottom.max(y);
    }
    let left = doc_left.max(0.0);
    let top = doc_top.max(0.0);
    let right = doc_right.min(viewport.document_width as f32);
    let bottom = doc_bottom.min(viewport.document_height as f32);
    if right <= left || bottom <= top {
        return None;
    }
    let (cx, cy) = layer.transform.centre(layer.width, layer.height);
    let theta = f64::from(layer.transform.rotation_degrees).to_radians();
    let (sin, cos) = theta.sin_cos();
    let mut min_u = f64::INFINITY;
    let mut min_v = f64::INFINITY;
    let mut max_u = f64::NEG_INFINITY;
    let mut max_v = f64::NEG_INFINITY;
    for (x, y) in [(left, top), (right, top), (left, bottom), (right, bottom)] {
        let rx = f64::from(x) - cx;
        let ry = f64::from(y) - cy;
        let u = (rx * cos + ry * sin) / sx + f64::from(layer.width) / 2.0;
        let v = (-rx * sin + ry * cos) / sy + f64::from(layer.height) / 2.0;
        min_u = min_u.min(u);
        min_v = min_v.min(v);
        max_u = max_u.max(u);
        max_v = max_v.max(v);
    }
    let tiles_x = mip_dim(layer.width, lod).div_ceil(256);
    let tiles_y = mip_dim(layer.height, lod).div_ceil(256);
    // Coarse tiles are indexed in mip space: one slice covers 256 mip pixels,
    // which is `256 * 2^lod` LOD 0 layer pixels. The bilinear footprint is two
    // mip texels, so the margin grows with the LOD instead of shrinking.
    let mip_scale = f64::from(1u32 << lod.min(3));
    let span = 256.0 * mip_scale;
    let margin = 2.0 * mip_scale;
    let tx0 = ((min_u - margin).max(0.0) / span).floor() as u32;
    let ty0 = ((min_v - margin).max(0.0) / span).floor() as u32;
    let tx1 = (((max_u + margin).max(0.0) / span).ceil() as u32).min(tiles_x);
    let ty1 = (((max_v + margin).max(0.0) / span).ceil() as u32).min(tiles_y);
    if tx1 <= tx0 || ty1 <= ty0 {
        return None;
    }
    Some((tx0, ty0, tx1, ty1))
}

fn dedicated_video_memory(device: &ID3D11Device) -> u64 {
    let Ok(dxgi) = device.cast::<IDXGIDevice>() else {
        return 0;
    };
    let Ok(adapter) = (unsafe { dxgi.GetAdapter() }) else {
        return 0;
    };
    let Ok(desc) = (unsafe { adapter.GetDesc() }) else {
        return 0;
    };
    desc.DedicatedVideoMemory as u64
}

/// Compile every kernel for its profiles into the disk cache on a background
/// thread, so the first interaction never pays the compile on the UI thread.
pub fn prewarm_shaders() {
    let cache = ShaderCache::new(ShaderCache::default_root());
    let _ = std::thread::Builder::new()
        .name("photrez-shader-cache".to_owned())
        .spawn(move || {
            let _ = compile_shader(Kernel::Vertex, VERTEX_TARGET, &cache);
            for profile in ShaderProfile::ALL {
                let _ = compile_shader(Kernel::CompositeTile, profile.target(), &cache);
                let _ = compile_shader(Kernel::CompositeClipBase, profile.target(), &cache);
            }
        });
}

/// Compile one kernel and create its shader object. A cached blob the driver
/// rejects is disposable: drop it, recompile once from source, and keep the
/// fresh entry only if creation succeeds.
fn compile_and_create<T>(
    cache: &ShaderCache,
    kernel: Kernel,
    target: &str,
    create: impl Fn(&[u8]) -> Result<T, GpuError>,
) -> Result<T, GpuError> {
    let from_cache = cache.load(&kernel.hlsl(), target).is_some();
    let bytecode = compile_shader(kernel, target, cache)?;
    match create(&bytecode) {
        Ok(shader) => Ok(shader),
        Err(_) if from_cache => {
            let path = cache.path(&kernel.hlsl(), target);
            let _ = std::fs::remove_file(&path);
            let fresh = compile_shader(kernel, target, cache)?;
            match create(&fresh) {
                Ok(shader) => Ok(shader),
                Err(fresh_error) => {
                    let _ = std::fs::remove_file(&path);
                    Err(fresh_error)
                }
            }
        }
        Err(error) => Err(error),
    }
}

fn compile_shader(kernel: Kernel, target: &str, cache: &ShaderCache) -> Result<Vec<u8>, GpuError> {
    let source = kernel.hlsl();
    if let Some(blob) = cache.load(&source, target) {
        return Ok(blob);
    }
    let entry = std::ffi::CString::new(kernel.entry())
        .map_err(|_| GpuError::ShaderCompile("entry point has a nul byte".to_string()))?;
    let target_name = std::ffi::CString::new(target)
        .map_err(|_| GpuError::ShaderCompile("target has a nul byte".to_string()))?;
    let mut code = None;
    let mut errors = None;
    unsafe {
        D3DCompile(
            source.as_ptr() as *const c_void,
            source.len(),
            PCSTR::from_raw(c"photrez".as_ptr().cast()),
            None,
            None::<&windows::Win32::Graphics::Direct3D::ID3DInclude>,
            PCSTR::from_raw(entry.as_ptr().cast()),
            PCSTR::from_raw(target_name.as_ptr().cast()),
            D3DCOMPILE_OPTIMIZATION_LEVEL3,
            0,
            &mut code,
            Some(&mut errors),
        )
    }
    .map_err(|error| {
        let message = errors
            .map(|blob| blob_message(&blob))
            .filter(|message| !message.is_empty())
            .unwrap_or_else(|| format!("{error:?}"));
        GpuError::ShaderCompile(message)
    })?;
    let Some(code) = code else {
        return Err(GpuError::ShaderCompile("no bytecode".to_string()));
    };
    let bytes = unsafe {
        std::slice::from_raw_parts(code.GetBufferPointer() as *const u8, code.GetBufferSize())
    }
    .to_vec();
    let _ = cache.store(&source, target, &bytes);
    Ok(bytes)
}

fn blob_message(blob: &windows::Win32::Graphics::Direct3D::ID3DBlob) -> String {
    let bytes = unsafe {
        std::slice::from_raw_parts(blob.GetBufferPointer() as *const u8, blob.GetBufferSize())
    };
    String::from_utf8_lossy(bytes).into_owned()
}

fn create_vertex_shader(
    device: &ID3D11Device,
    bytecode: &[u8],
) -> Result<ID3D11VertexShader, GpuError> {
    let mut shader = None;
    unsafe { device.CreateVertexShader(bytecode, None, Some(&mut shader)) }
        .map_err(|error| direct3d("CreateVertexShader", error))?;
    shader.ok_or(GpuError::DeviceUnavailable)
}

fn create_pixel_shader(
    device: &ID3D11Device,
    bytecode: &[u8],
) -> Result<ID3D11PixelShader, GpuError> {
    let mut shader = None;
    unsafe { device.CreatePixelShader(bytecode, None, Some(&mut shader)) }
        .map_err(|error| direct3d("CreatePixelShader", error))?;
    shader.ok_or(GpuError::DeviceUnavailable)
}

fn create_rasterizer(device: &ID3D11Device) -> Result<ID3D11RasterizerState, GpuError> {
    let desc = D3D11_RASTERIZER_DESC {
        FillMode: D3D11_FILL_SOLID,
        CullMode: D3D11_CULL_NONE,
        FrontCounterClockwise: windows::core::BOOL(0),
        DepthBias: 0,
        DepthBiasClamp: 0.0,
        SlopeScaledDepthBias: 0.0,
        DepthClipEnable: windows::core::BOOL(1),
        ScissorEnable: windows::core::BOOL(0),
        MultisampleEnable: windows::core::BOOL(0),
        AntialiasedLineEnable: windows::core::BOOL(0),
    };
    let mut state = None;
    unsafe { device.CreateRasterizerState(&desc, Some(&mut state)) }
        .map_err(|error| direct3d("CreateRasterizerState", error))?;
    state.ok_or(GpuError::DeviceUnavailable)
}

/// Blending is part of the composite kernel, so the fixed-function stage is
/// disabled and only the write mask is set.
fn create_blend_state(device: &ID3D11Device) -> Result<ID3D11BlendState, GpuError> {
    let mut desc = D3D11_BLEND_DESC::default();
    desc.RenderTarget[0].RenderTargetWriteMask = D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8;
    let mut state = None;
    unsafe { device.CreateBlendState(&desc, Some(&mut state)) }
        .map_err(|error| direct3d("CreateBlendState", error))?;
    state.ok_or(GpuError::DeviceUnavailable)
}

fn create_constant_buffer(
    device: &ID3D11Device,
    byte_width: u32,
) -> Result<ID3D11Buffer, GpuError> {
    let desc = D3D11_BUFFER_DESC {
        ByteWidth: byte_width,
        Usage: D3D11_USAGE_DYNAMIC,
        BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
        CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
        MiscFlags: 0,
        StructureByteStride: 0,
    };
    let mut buffer = None;
    unsafe { device.CreateBuffer(&desc, None, Some(&mut buffer)) }
        .map_err(|error| direct3d("CreateBuffer", error))?;
    buffer.ok_or(GpuError::DeviceUnavailable)
}

fn create_tile_array(
    device: &ID3D11Device,
    slices: u32,
) -> Result<(ID3D11Texture2D, ID3D11ShaderResourceView), GpuError> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: 256,
        Height: 256,
        MipLevels: 1,
        ArraySize: slices,
        Format: DXGI_FORMAT_R8G8B8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
        CPUAccessFlags: 0,
        MiscFlags: 0,
    };
    let mut texture = None;
    unsafe { device.CreateTexture2D(&desc, None, Some(&mut texture)) }
        .map_err(|error| direct3d("CreateTexture2D", error))?;
    let texture: ID3D11Texture2D = texture.ok_or(GpuError::DeviceUnavailable)?;
    let mut view = None;
    unsafe { device.CreateShaderResourceView(&texture, None, Some(&mut view)) }
        .map_err(|error| direct3d("CreateShaderResourceView", error))?;
    Ok((texture, view.ok_or(GpuError::DeviceUnavailable)?))
}

fn create_mask_tile_array(
    device: &ID3D11Device,
    edge: u32,
    slices: u32,
) -> Result<(ID3D11Texture2D, ID3D11ShaderResourceView), GpuError> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: edge,
        Height: edge,
        MipLevels: 1,
        ArraySize: slices,
        Format: DXGI_FORMAT_R8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
        CPUAccessFlags: 0,
        MiscFlags: 0,
    };
    let mut texture = None;
    unsafe { device.CreateTexture2D(&desc, None, Some(&mut texture)) }
        .map_err(|error| direct3d("CreateTexture2D", error))?;
    let texture: ID3D11Texture2D = texture.ok_or(GpuError::DeviceUnavailable)?;
    let mut view = None;
    unsafe { device.CreateShaderResourceView(&texture, None, Some(&mut view)) }
        .map_err(|error| direct3d("CreateShaderResourceView", error))?;
    Ok((texture, view.ok_or(GpuError::DeviceUnavailable)?))
}

fn create_dummy_r8_texture(
    device: &ID3D11Device,
) -> Result<(ID3D11Texture2D, ID3D11ShaderResourceView), GpuError> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: 1,
        Height: 1,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_R8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
        CPUAccessFlags: 0,
        MiscFlags: 0,
    };
    let mut texture = None;
    unsafe { device.CreateTexture2D(&desc, None, Some(&mut texture)) }
        .map_err(|error| direct3d("CreateTexture2D", error))?;
    let texture: ID3D11Texture2D = texture.ok_or(GpuError::DeviceUnavailable)?;
    let mut view = None;
    unsafe { device.CreateShaderResourceView(&texture, None, Some(&mut view)) }
        .map_err(|error| direct3d("CreateShaderResourceView", error))?;
    Ok((texture, view.ok_or(GpuError::DeviceUnavailable)?))
}

fn create_indirection(
    device: &ID3D11Device,
) -> Result<(ID3D11Texture2D, ID3D11ShaderResourceView), GpuError> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: MAX_TILES,
        Height: MAX_TILES,
        MipLevels: 1,
        ArraySize: MAX_LAYERS,
        Format: DXGI_FORMAT_R16_UINT,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
        CPUAccessFlags: 0,
        MiscFlags: 0,
    };
    let mut texture = None;
    unsafe { device.CreateTexture2D(&desc, None, Some(&mut texture)) }
        .map_err(|error| direct3d("CreateTexture2D", error))?;
    let texture: ID3D11Texture2D = texture.ok_or(GpuError::DeviceUnavailable)?;
    let mut view = None;
    unsafe { device.CreateShaderResourceView(&texture, None, Some(&mut view)) }
        .map_err(|error| direct3d("CreateShaderResourceView", error))?;
    Ok((texture, view.ok_or(GpuError::DeviceUnavailable)?))
}

/// Subresource index for a texture with one mip level.
fn subresource_index(mip: u32, array_slice: u32, mip_levels: u32) -> u32 {
    mip + array_slice * mip_levels
}

/// Test-only: a real device from the hardware driver, or WARP.
#[cfg(feature = "test-support")]
pub fn create_test_device() -> Option<ID3D11Device> {
    use windows::Win32::Graphics::Direct3D::{
        D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP, D3D_FEATURE_LEVEL_10_1,
        D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1,
    };
    use windows::Win32::Graphics::Direct3D11::{
        D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION, D3D11CreateDevice,
    };

    let levels = [
        D3D_FEATURE_LEVEL_11_1,
        D3D_FEATURE_LEVEL_11_0,
        D3D_FEATURE_LEVEL_10_1,
    ];
    for driver in [D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP] {
        let mut device = None;
        let mut level = D3D_FEATURE_LEVEL(0);
        let created = unsafe {
            D3D11CreateDevice(
                None,
                driver,
                windows::Win32::Foundation::HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                Some(&levels),
                D3D11_SDK_VERSION,
                Some(&mut device),
                Some(&mut level),
                None,
            )
        };
        if created.is_ok() {
            return device;
        }
    }
    None
}

/// Read a texture back as row-major RGBA8.
fn read_texture(
    device: &ID3D11Device,
    context: &ID3D11DeviceContext,
    texture: &ID3D11Texture2D,
    width: u32,
    height: u32,
) -> Option<Vec<u8>> {
    use windows::Win32::Graphics::Direct3D11::{
        D3D11_CPU_ACCESS_READ, D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE, D3D11_USAGE_STAGING,
    };

    let desc = D3D11_TEXTURE2D_DESC {
        Width: width,
        Height: height,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_R8G8B8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_STAGING,
        BindFlags: 0,
        CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
        MiscFlags: 0,
    };
    let mut staging = None;
    unsafe { device.CreateTexture2D(&desc, None, Some(&mut staging)) }.ok()?;
    let staging: ID3D11Texture2D = staging?;
    unsafe { context.CopyResource(&staging, texture) };
    let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
    unsafe { context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped)) }.ok()?;
    let mut out = vec![0u8; (width * height * 4) as usize];
    for row in 0..height as usize {
        let source = unsafe {
            std::slice::from_raw_parts(
                (mapped.pData as *const u8).add(row * mapped.RowPitch as usize),
                (width * 4) as usize,
            )
        };
        out[row * width as usize * 4..(row + 1) * width as usize * 4].copy_from_slice(source);
    }
    unsafe { context.Unmap(&staging, 0) };
    Some(out)
}

#[cfg(feature = "test-support")]
impl GpuBackend {
    /// Test-only: the presented texture as row-major RGBA8.
    pub fn read_presented_rgba(&self, presented: &PresentedTexture) -> Option<Vec<u8>> {
        read_texture(
            &self.device,
            &self.context,
            &presented.texture,
            presented.width,
            presented.height,
        )
    }
}

#[cfg(test)]
mod tests;
