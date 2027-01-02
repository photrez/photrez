#![allow(unsafe_code)]

use std::collections::{HashMap, VecDeque};
use std::ptr::NonNull;
use std::time::{Duration, Instant};

use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::ProtocolObject;
use objc2_foundation::NSString;
#[cfg(any(test, feature = "test-support"))]
use objc2_metal::MTLCreateSystemDefaultDevice;
use objc2_metal::{
    MTLBlitCommandEncoder, MTLBlitOption, MTLBuffer, MTLClearColor, MTLCommandBuffer,
    MTLCommandBufferStatus, MTLCommandEncoder, MTLCommandQueue, MTLCompileOptions, MTLDevice,
    MTLLibrary, MTLLoadAction, MTLOrigin, MTLPixelFormat, MTLPrimitiveType,
    MTLRenderCommandEncoder, MTLRenderPassDescriptor, MTLRenderPipelineDescriptor,
    MTLRenderPipelineState, MTLResourceOptions, MTLSize, MTLStorageMode, MTLStoreAction,
    MTLTexture, MTLTextureDescriptor, MTLTextureType, MTLTextureUsage, MTLViewport,
};

use crate::clipping::{
    LayerClipPlan, MASK_MODE_NONE, MASK_MODE_SAMPLED, MASK_MODE_UNIFORM, resolve_clip_plan,
    safe_below_cache_active, visible_mask_tiles,
};
use crate::frame::{CropPreview, FrameSource, GpuLayerMask, LayerDesc, Viewport};
use crate::lod::{PRELOAD_LOD, mip_dim, select_lod};
use crate::self_test::{CanaryFixture, canary_viewport, verify_canary_rgba};
use crate::shader_msl::{
    COMPOSITE_CLIP_BASE_ENTRY, COMPOSITE_ENTRY, COMPOSITE_PARAMS_BYTES, CompositeParams,
    VERTEX_ENTRY, composite_msl,
};
use crate::tile_pool::{Resident, TileKey, TilePool, indirection_map, pool_capacity_for_limits};

/// Largest viewport texture this backend creates.
pub const MAX_TEXTURE_DIM: u32 = 8192;
/// Maximum indirection slices.
pub const MAX_LAYERS: u32 = 256;
/// Indirection map edge: one entry per LOD 0 tile of a 16K document.
pub const MAX_TILES: u32 = 64;

const COLD_UPLOAD_CAP: Duration = Duration::from_millis(50);
const PREFERRED_POOL_CAPACITY: u32 = 512;
const PREFERRED_MASK_POOL_CAPACITY: u32 = 256;
const METAL_MAX_ARRAY_LAYERS: u32 = 2048;
const BUFFER_ROW_ALIGNMENT: usize = 256;

type Device = Retained<ProtocolObject<dyn MTLDevice>>;
type CommandQueue = Retained<ProtocolObject<dyn MTLCommandQueue>>;
type CommandBuffer = Retained<ProtocolObject<dyn MTLCommandBuffer>>;
type Texture = Retained<ProtocolObject<dyn MTLTexture>>;
type PipelineState = Retained<ProtocolObject<dyn MTLRenderPipelineState>>;

/// Why a GPU frame was refused.
#[derive(Debug)]
pub enum GpuError {
    DeviceUnavailable,
    TooManyLayers {
        layers: usize,
    },
    TextureTooLarge {
        width: u32,
        height: u32,
    },
    ShaderCompile(String),
    Metal {
        operation: &'static str,
        message: String,
    },
    SelfTestFailed(String),
    SimulatedFailure,
    NoTextureBudget,
}

impl std::fmt::Display for GpuError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            GpuError::DeviceUnavailable => write!(f, "the window has no GPU device"),
            GpuError::TooManyLayers { layers } => {
                write!(f, "{layers} layers exceed the layer limit")
            }
            GpuError::TextureTooLarge { width, height } => {
                write!(f, "{width}x{height} exceeds the GPU texture size limit")
            }
            GpuError::ShaderCompile(message) => write!(f, "shader compile failed: {message}"),
            GpuError::Metal { operation, message } => write!(f, "{operation} failed: {message}"),
            GpuError::SelfTestFailed(message) => {
                write!(f, "GPU startup self-test failed: {message}")
            }
            GpuError::SimulatedFailure => write!(f, "simulated GPU failure"),
            GpuError::NoTextureBudget => write!(f, "the tile pool has no free slice"),
        }
    }
}

impl std::error::Error for GpuError {}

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
    pub uploads_deferred: bool,
}

/// The composed viewport texture plus the device generation it belongs to.
#[derive(Clone)]
pub struct PresentedTexture {
    texture: Texture,
    width: u32,
    height: u32,
    generation: u64,
}

impl PresentedTexture {
    pub fn texture(&self) -> &Texture {
        &self.texture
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
}

struct Targets {
    width: u32,
    height: u32,
    textures: [Texture; 2],
    clip_base_alpha: Texture,
}

struct BelowCache {
    key: Option<u64>,
    width: u32,
    height: u32,
    texture: Texture,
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

struct FrameContext<'a> {
    source: &'a dyn FrameSource,
    viewport: Viewport,
    lod: u32,
    start: Instant,
    command_buffer: &'a ProtocolObject<dyn MTLCommandBuffer>,
}

struct LayerPass {
    index: usize,
    layer: LayerDesc,
    plan: LayerClipPlan,
    read: usize,
    write: usize,
}

fn fnv(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

fn metal_err(operation: &'static str, message: impl Into<String>) -> GpuError {
    GpuError::Metal {
        operation,
        message: message.into(),
    }
}

/// The macOS Metal viewport backend for one window.
pub struct GpuBackend {
    device: Device,
    command_queue: CommandQueue,
    generation: u64,
    capacity: u32,
    mask_capacity: u32,
    max_texture_dim: u32,
    max_layers: u32,

    tiles: Texture,
    indirection: Texture,
    indirection_hashes: HashMap<u32, u64>,
    pool: TilePool,
    mask_tiles: Texture,
    mask_tiles_allocated: bool,
    mask_indirection: Texture,
    mask_indirection_hashes: HashMap<u32, u64>,
    mask_pool: TilePool,
    dummy_clip_alpha: Texture,
    last_resident: HashMap<(u64, u32, u32, u32), TileKey>,
    layer_dims: HashMap<u64, (u32, u32)>,
    crop_preview: CropPreview,

    composite_pipeline: PipelineState,
    clip_base_pipeline: PipelineState,

    targets: Option<Targets>,
    below: Option<BelowCache>,
    in_flight_command_buffers: VecDeque<CommandBuffer>,
    upload_budget: Duration,
    cold_upload_cap: Duration,
    fail_after: Option<u64>,
    frames: u64,
    stats: FrameStats,
}

impl GpuBackend {
    /// Build the backend on the host window's Metal device/queue and run the 16x16 startup self-test.
    pub fn new(
        device: Device,
        command_queue: CommandQueue,
        generation: u64,
    ) -> Result<Self, GpuError> {
        let mut backend = Self::new_untested(device, command_queue, generation)?;
        backend.run_startup_self_test()?;
        Ok(backend)
    }

    fn new_untested(
        device: Device,
        command_queue: CommandQueue,
        generation: u64,
    ) -> Result<Self, GpuError> {
        autoreleasepool(|_| {
            let max_texture_dim = MAX_TEXTURE_DIM;
            let max_layers = MAX_LAYERS;
            let capacity =
                pool_capacity_for_limits(METAL_MAX_ARRAY_LAYERS, PREFERRED_POOL_CAPACITY);
            let mask_capacity =
                pool_capacity_for_limits(METAL_MAX_ARRAY_LAYERS, PREFERRED_MASK_POOL_CAPACITY);

            let source = NSString::from_str(&composite_msl());
            let compile_options = MTLCompileOptions::new();
            let library = device
                .newLibraryWithSource_options_error(&source, Some(&compile_options))
                .map_err(|error| GpuError::ShaderCompile(error.to_string()))?;

            let vertex_fn = library
                .newFunctionWithName(&NSString::from_str(VERTEX_ENTRY))
                .ok_or_else(|| GpuError::ShaderCompile(format!("missing {VERTEX_ENTRY}")))?;
            let fragment_fn = library
                .newFunctionWithName(&NSString::from_str(COMPOSITE_ENTRY))
                .ok_or_else(|| GpuError::ShaderCompile(format!("missing {COMPOSITE_ENTRY}")))?;
            let clip_base_fn = library
                .newFunctionWithName(&NSString::from_str(COMPOSITE_CLIP_BASE_ENTRY))
                .ok_or_else(|| {
                    GpuError::ShaderCompile(format!("missing {COMPOSITE_CLIP_BASE_ENTRY}"))
                })?;

            let pipeline_desc = MTLRenderPipelineDescriptor::new();
            pipeline_desc.setLabel(Some(&NSString::from_str("photrez_composite_pipeline")));
            pipeline_desc.setVertexFunction(Some(vertex_fn.as_ref()));
            pipeline_desc.setFragmentFunction(Some(fragment_fn.as_ref()));
            // SAFETY: Color attachment slot 0 is always valid on MTLRenderPipelineDescriptor.
            let color_attachment =
                unsafe { pipeline_desc.colorAttachments().objectAtIndexedSubscript(0) };
            color_attachment.setPixelFormat(MTLPixelFormat::RGBA8Unorm);
            color_attachment.setBlendingEnabled(false);

            let composite_pipeline = device
                .newRenderPipelineStateWithDescriptor_error(&pipeline_desc)
                .map_err(|error| metal_err("create_render_pipeline", error.to_string()))?;

            let clip_desc = MTLRenderPipelineDescriptor::new();
            clip_desc.setLabel(Some(&NSString::from_str(
                "photrez_composite_clip_base_pipeline",
            )));
            clip_desc.setVertexFunction(Some(vertex_fn.as_ref()));
            clip_desc.setFragmentFunction(Some(clip_base_fn.as_ref()));
            // SAFETY: Color attachment slots 0 and 1 are always valid on MTLRenderPipelineDescriptor.
            unsafe {
                let color0 = clip_desc.colorAttachments().objectAtIndexedSubscript(0);
                color0.setPixelFormat(MTLPixelFormat::RGBA8Unorm);
                color0.setBlendingEnabled(false);
                let color1 = clip_desc.colorAttachments().objectAtIndexedSubscript(1);
                color1.setPixelFormat(MTLPixelFormat::R8Unorm);
                color1.setBlendingEnabled(false);
            }
            let clip_base_pipeline = device
                .newRenderPipelineStateWithDescriptor_error(&clip_desc)
                .map_err(|error| metal_err("create_clip_base_pipeline", error.to_string()))?;

            let tiles = create_texture_array(
                &device,
                MTLPixelFormat::RGBA8Unorm,
                256,
                256,
                capacity,
                MTLTextureUsage::ShaderRead,
            )?;
            let indirection = create_texture_array(
                &device,
                MTLPixelFormat::R16Uint,
                MAX_TILES,
                MAX_TILES,
                max_layers,
                MTLTextureUsage::ShaderRead,
            )?;
            let mask_tiles = create_texture_array(
                &device,
                MTLPixelFormat::R8Unorm,
                1,
                1,
                1,
                MTLTextureUsage::ShaderRead,
            )?;
            let mask_indirection = create_texture_array(
                &device,
                MTLPixelFormat::R16Uint,
                MAX_TILES,
                MAX_TILES,
                max_layers,
                MTLTextureUsage::ShaderRead,
            )?;
            let dummy_clip_alpha = create_texture_2d(
                &device,
                MTLPixelFormat::R8Unorm,
                1,
                1,
                MTLTextureUsage::ShaderRead,
            )?;

            Ok(Self {
                device,
                command_queue,
                generation,
                capacity,
                mask_capacity,
                max_texture_dim,
                max_layers,
                tiles,
                indirection,
                indirection_hashes: HashMap::new(),
                pool: TilePool::new(capacity),
                mask_tiles,
                mask_tiles_allocated: false,
                mask_indirection,
                mask_indirection_hashes: HashMap::new(),
                mask_pool: TilePool::new(mask_capacity),
                dummy_clip_alpha,
                last_resident: HashMap::new(),
                layer_dims: HashMap::new(),
                crop_preview: CropPreview::default(),
                composite_pipeline,
                clip_base_pipeline,
                targets: None,
                below: None,
                in_flight_command_buffers: VecDeque::new(),
                upload_budget: Duration::from_millis(2),
                cold_upload_cap: COLD_UPLOAD_CAP,
                fail_after: crate::fail_after_from_env(),
                frames: 0,
                stats: FrameStats::default(),
            })
        })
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
                &self.command_queue,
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
            && let Ok(mask_tiles) = create_texture_array(
                &self.device,
                MTLPixelFormat::R8Unorm,
                1,
                1,
                1,
                MTLTextureUsage::ShaderRead,
            )
        {
            self.mask_tiles = mask_tiles;
            self.mask_tiles_allocated = false;
        }
        self.last_resident.clear();
        self.layer_dims.clear();
        self.targets = None;
        self.below = None;
        self.in_flight_command_buffers.clear();
        result
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn capacity(&self) -> u32 {
        self.capacity
    }

    pub fn max_texture_dim(&self) -> u32 {
        self.max_texture_dim
    }

    pub fn max_layers(&self) -> u32 {
        self.max_layers
    }

    pub fn stats(&self) -> FrameStats {
        self.stats
    }

    pub fn set_simulated_fail_after(&mut self, frames: Option<u64>) {
        self.fail_after = frames;
    }

    pub fn set_upload_budget(&mut self, budget: Duration) {
        self.upload_budget = budget;
    }

    #[cfg(test)]
    fn set_cold_upload_cap(&mut self, cap: Duration) {
        self.cold_upload_cap = cap;
    }

    pub fn set_crop_preview(&mut self, crop: CropPreview) {
        self.crop_preview = crop;
    }

    pub fn clear_resident_fallbacks(&mut self) {
        self.last_resident.clear();
    }

    /// Composite one frame into internal `RGBA8Unorm` ping-pong targets on the shared queue.
    pub fn compose(
        &mut self,
        source: &dyn FrameSource,
        viewport: Viewport,
        active_layer: Option<usize>,
    ) -> Result<PresentedTexture, GpuError> {
        autoreleasepool(|_| self.compose_in_pool(source, viewport, active_layer))
    }

    fn check_in_flight_errors(&mut self) -> Result<(), GpuError> {
        let mut failed_message: Option<String> = None;
        self.in_flight_command_buffers
            .retain(|buffer| match buffer.status() {
                MTLCommandBufferStatus::Completed => false,
                MTLCommandBufferStatus::Error => {
                    if failed_message.is_none() {
                        failed_message = Some(
                            buffer
                                .error()
                                .map(|error| error.to_string())
                                .unwrap_or_else(|| "previous command buffer failed".to_owned()),
                        );
                    }
                    false
                }
                _ => true,
            });
        if let Some(message) = failed_message {
            self.in_flight_command_buffers.clear();
            return Err(metal_err("command_buffer", message));
        }
        Ok(())
    }

    fn invalidate_unsubmitted_state(&mut self) {
        self.pool.reset();
        self.indirection_hashes.clear();
        self.mask_pool.reset();
        self.mask_indirection_hashes.clear();
        self.last_resident.clear();
        if let Some(cache) = &mut self.below {
            cache.key = None;
        }
    }

    fn compose_in_pool(
        &mut self,
        source: &dyn FrameSource,
        viewport: Viewport,
        active_layer: Option<usize>,
    ) -> Result<PresentedTexture, GpuError> {
        self.check_in_flight_errors()?;

        self.frames = self.frames.wrapping_add(1);
        if let Some(limit) = self.fail_after
            && self.frames > limit
        {
            return Err(GpuError::SimulatedFailure);
        }
        let layers = source.layer_count();
        if layers > self.max_layers as usize {
            return Err(GpuError::TooManyLayers { layers });
        }
        if viewport.texture_width == 0
            || viewport.texture_height == 0
            || viewport.texture_width > self.max_texture_dim
            || viewport.texture_height > self.max_texture_dim
        {
            return Err(GpuError::TextureTooLarge {
                width: viewport.texture_width,
                height: viewport.texture_height,
            });
        }
        let lod = select_lod(viewport.scale());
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
        let command_buffer = self
            .command_queue
            .commandBuffer()
            .ok_or_else(|| metal_err("command_buffer", "queue returned nil command buffer"))?;
        let frame_ctx = FrameContext {
            source,
            viewport,
            lod,
            start,
            command_buffer: &command_buffer,
        };

        let read = match self.record_frame(&frame_ctx, active_layer) {
            Ok(read) => read,
            Err(error) => {
                self.invalidate_unsubmitted_state();
                return Err(error);
            }
        };

        command_buffer.commit();
        self.in_flight_command_buffers.push_back(command_buffer);

        let targets = self.targets.as_ref().ok_or(GpuError::DeviceUnavailable)?;
        Ok(PresentedTexture {
            texture: targets.textures[read].clone(),
            width: targets.width,
            height: targets.height,
            generation: self.generation,
        })
    }

    fn record_frame(
        &mut self,
        frame_ctx: &FrameContext<'_>,
        active_layer: Option<usize>,
    ) -> Result<usize, GpuError> {
        let layers = frame_ctx.source.layer_count();
        self.preload(frame_ctx)?;

        let clip_plan = resolve_clip_plan(frame_ctx.source);
        let requested_active = active_layer.unwrap_or(layers).min(layers);
        let active = safe_below_cache_active(&clip_plan, requested_active);
        let below_key = (active > 0).then(|| {
            self.below_cache_key(frame_ctx.source, frame_ctx.viewport, frame_ctx.lod, active)
        });

        let mut read = 0usize;
        let mut write = 1usize;
        let mut start_layer = 0usize;
        self.stats.below_cache_hit = false;
        self.stats.below_cache_stored = false;
        if active > 0 {
            let hit = match (&self.below, below_key) {
                (Some(cache), Some(key)) if cache.key == Some(key) => {
                    let targets = self.targets.as_ref().ok_or(GpuError::DeviceUnavailable)?;
                    copy_texture_2d(
                        frame_ctx.command_buffer,
                        &cache.texture,
                        &targets.textures[read],
                        targets.width,
                        targets.height,
                    )?;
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
            self.clear_target(frame_ctx.command_buffer, read)?;
        }

        let mut clip_base_has_alpha = false;
        for (index, layer_plan) in clip_plan.iter().enumerate().skip(start_layer) {
            if !layer_plan.clipped_to_base {
                clip_base_has_alpha = false;
            }
            if !layer_plan.skip && (!layer_plan.clipped_to_base || clip_base_has_alpha) {
                let pass = LayerPass {
                    index,
                    layer: frame_ctx.source.layer(index),
                    plan: *layer_plan,
                    read,
                    write,
                };
                if self.draw_layer(frame_ctx, pass)? {
                    read = write;
                    write = 1 - write;
                    if layer_plan.record_base_alpha {
                        clip_base_has_alpha = true;
                    }
                } else if layer_plan.record_base_alpha {
                    clip_base_has_alpha = false;
                }
            }
            self.stats.layers += 1;
            if active > 0 && index + 1 == active && !self.stats.uploads_deferred {
                self.store_below(frame_ctx.command_buffer, read, below_key)?;
            }
        }
        self.stats.tiles_resident = self.pool.len() as u32;
        self.stats.tile_evictions = self.pool.evictions();
        self.stats.mask_tiles_resident = self.mask_pool.len() as u32;
        self.prune_last_resident();
        Ok(read)
    }

    fn preload(&mut self, frame_ctx: &FrameContext<'_>) -> Result<(), GpuError> {
        if frame_ctx.lod == 0 || frame_ctx.lod != PRELOAD_LOD {
            return Ok(());
        }
        for index in 0..frame_ctx.source.layer_count() {
            let layer = frame_ctx.source.layer(index);
            let Some((tx0, ty0, tx1, ty1)) =
                visible_tiles(&frame_ctx.viewport, &layer, PRELOAD_LOD, self.crop_preview)
            else {
                continue;
            };
            for ty in ty0..ty1 {
                for tx in tx0..tx1 {
                    if frame_ctx.start.elapsed() >= self.upload_budget {
                        return Ok(());
                    }
                    let _ =
                        self.stream_coarse_tile(frame_ctx, index, &layer, PRELOAD_LOD, tx, ty)?;
                }
            }
        }
        Ok(())
    }

    fn stream_coarse_tile(
        &mut self,
        frame_ctx: &FrameContext<'_>,
        index: usize,
        layer: &LayerDesc,
        lod: u32,
        tile_x: u32,
        tile_y: u32,
    ) -> Result<Option<u32>, GpuError> {
        let hash = crate::mips::coarse_hash(frame_ctx.source, index, layer, lod, tile_x, tile_y);
        let key = TileKey {
            layer: layer.uid,
            block: hash,
            lod,
            tx: tile_x,
            ty: tile_y,
        };
        let address = (layer.uid, lod, tile_x, tile_y);
        if let Some(slice) = self.pool.get(&key) {
            self.last_resident.insert(address, key);
            return Ok(Some(slice));
        }
        if !crate::mips::coarse_has_blocks(frame_ctx.source, index, layer, lod, tile_x, tile_y) {
            self.last_resident.remove(&address);
            return Ok(None);
        }
        let complete_upload = frame_ctx.source.layer_requires_complete_upload(index);
        let last_resident = self.last_resident_slice(address);
        if !complete_upload
            && frame_ctx.start.elapsed() >= self.upload_budget
            && last_resident.is_some()
        {
            self.stats.uploads_deferred = true;
            self.touch_last_resident(address);
            return Ok(last_resident);
        }
        let deadline = if complete_upload {
            None
        } else {
            let budget = if last_resident.is_some() {
                self.upload_budget
            } else {
                self.upload_budget.max(self.cold_upload_cap)
            };
            frame_ctx.start.checked_add(budget)
        };
        let Some(tile) = crate::mips::assemble(
            frame_ctx.source,
            index,
            layer,
            lod,
            tile_x,
            tile_y,
            deadline,
        ) else {
            return Ok(None);
        };
        if !tile.complete {
            self.stats.uploads_deferred = true;
            if last_resident.is_some() {
                self.touch_last_resident(address);
                return Ok(last_resident);
            }
            return Ok(None);
        }
        if !tile.has_content {
            self.last_resident.remove(&address);
            return Ok(None);
        }
        let Some(resident) = self.pool.acquire(key) else {
            return Ok(None);
        };
        let slice = match resident {
            Resident::Hit(slice) => slice,
            Resident::Upload(slice) => {
                upload_texture_slice(
                    &self.device,
                    frame_ctx.command_buffer,
                    SliceUpload {
                        texture: &self.tiles,
                        slice,
                        width: tile.width,
                        height: tile.height,
                        bytes_per_pixel: 4,
                        pixels: &tile.pixels,
                    },
                )?;
                self.stats.tile_uploads += 1;
                slice
            }
        };
        self.last_resident.insert(address, key);
        Ok(Some(slice))
    }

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

    fn touch_last_resident(&mut self, address: (u64, u32, u32, u32)) {
        if let Some(key) = self.last_resident.get(&address).copied() {
            let _ = self.pool.get(&key);
        }
    }

    fn prune_last_resident(&mut self) {
        if self.last_resident.len() <= self.pool.capacity() as usize * 2 {
            return;
        }
        let pool = &self.pool;
        self.last_resident.retain(|_, key| pool.contains(key));
    }

    fn draw_layer(
        &mut self,
        frame_ctx: &FrameContext<'_>,
        pass: LayerPass,
    ) -> Result<bool, GpuError> {
        let lod = effective_layer_lod(&pass.layer, frame_ctx.lod);
        let coarse_x = mip_dim(pass.layer.width, lod).div_ceil(256);
        let coarse_y = mip_dim(pass.layer.height, lod).div_ceil(256);
        if coarse_x > MAX_TILES || coarse_y > MAX_TILES {
            return Err(GpuError::TextureTooLarge {
                width: pass.layer.width,
                height: pass.layer.height,
            });
        }
        let Some((tx0, ty0, tx1, ty1)) =
            visible_tiles(&frame_ctx.viewport, &pass.layer, lod, self.crop_preview)
        else {
            self.upload_indirection(
                frame_ctx.command_buffer,
                pass.index as u32,
                &indirection_map(coarse_x, coarse_y, |_, _| None),
                coarse_x,
                coarse_y,
            )?;
            return Ok(false);
        };
        let needed = u64::from(tx1 - tx0) * u64::from(ty1 - ty0);
        if needed > u64::from(self.pool.capacity()) {
            return Err(GpuError::NoTextureBudget);
        }
        let mut resident: HashMap<(u32, u32), u32> = HashMap::new();
        for ty in ty0..ty1 {
            for tx in tx0..tx1 {
                if let Some(slice) =
                    self.stream_coarse_tile(frame_ctx, pass.index, &pass.layer, lod, tx, ty)?
                {
                    resident.insert((tx, ty), slice);
                }
            }
        }
        let map = indirection_map(coarse_x, coarse_y, |tx, ty| {
            resident.get(&(tx, ty)).copied()
        });
        self.upload_indirection(
            frame_ctx.command_buffer,
            pass.index as u32,
            &map,
            coarse_x,
            coarse_y,
        )?;

        let mask_params = self.prepare_layer_mask(frame_ctx, pass.index, &pass.layer)?;

        let (sin_theta, cos_theta) = pass.layer.transform.rotation_degrees.to_radians().sin_cos();
        let params = CompositeParams {
            viewport: [
                frame_ctx.viewport.texture_width as f32,
                frame_ctx.viewport.texture_height as f32,
                frame_ctx.viewport.document_width as f32,
                frame_ctx.viewport.document_height as f32,
            ],
            page: [
                frame_ctx.viewport.page_x,
                frame_ctx.viewport.page_y,
                frame_ctx.viewport.page_width,
                frame_ctx.viewport.page_height,
            ],
            layer_size: [
                pass.layer.width as f32,
                pass.layer.height as f32,
                pass.layer.opacity as f32,
                lod as f32,
            ],
            transform: [
                pass.layer.transform.x,
                pass.layer.transform.y,
                pass.layer.transform.scale_x,
                pass.layer.transform.scale_y,
            ],
            rotation: [
                cos_theta,
                sin_theta,
                if pass.layer.transform.flip_h {
                    1.0
                } else {
                    0.0
                },
                if pass.layer.transform.flip_v {
                    1.0
                } else {
                    0.0
                },
            ],
            adjust: [
                pass.layer.adjustment.brightness,
                pass.layer.adjustment.contrast,
                pass.layer.adjustment.saturation,
                0.0,
            ],
            misc: [pass.layer.blend.index(), pass.index as u32, 0, 0],
            crop: [
                self.crop_preview.offset_x,
                self.crop_preview.offset_y,
                self.crop_preview.cos,
                self.crop_preview.sin,
            ],
            crop_pivot: [
                self.crop_preview.pivot_x,
                self.crop_preview.pivot_y,
                if self.crop_preview.has_pivot {
                    1.0
                } else {
                    0.0
                },
                0.0,
            ],
            mask_size: [
                mask_params.width,
                mask_params.height,
                mask_params.default_value,
                mask_params.uniform_effective,
            ],
            mask_transform: mask_params.transform,
            mask_rotation: mask_params.rotation,
            mask_misc: [
                mask_params.mode,
                mask_params.inverted,
                mask_params.indirection_slice,
                u32::from(pass.plan.clipped_to_base),
            ],
        };

        let targets = self.targets.as_ref().ok_or(GpuError::DeviceUnavailable)?;
        let pass_desc = if pass.plan.record_base_alpha {
            make_clear_clip_base_render_pass(
                &targets.textures[pass.write],
                &targets.clip_base_alpha,
            )
        } else {
            make_clear_render_pass(&targets.textures[pass.write])
        };
        let encoder = frame_ctx
            .command_buffer
            .renderCommandEncoderWithDescriptor(&pass_desc)
            .ok_or_else(|| metal_err("render_encoder", "command buffer returned nil encoder"))?;
        if pass.plan.record_base_alpha {
            encoder.setRenderPipelineState(&self.clip_base_pipeline);
        } else {
            encoder.setRenderPipelineState(&self.composite_pipeline);
        }
        encoder.setViewport(MTLViewport {
            originX: 0.0,
            originY: 0.0,
            width: f64::from(frame_ctx.viewport.texture_width),
            height: f64::from(frame_ctx.viewport.texture_height),
            znear: 0.0,
            zfar: 1.0,
        });
        let clip_texture = if pass.plan.record_base_alpha {
            &self.dummy_clip_alpha
        } else {
            &targets.clip_base_alpha
        };
        // SAFETY: `params` lives for this call, matches MSL buffer(0), and all bound textures live on this device.
        unsafe {
            encoder.setFragmentBytes_length_atIndex(
                NonNull::from(&params).cast(),
                COMPOSITE_PARAMS_BYTES,
                0,
            );
            encoder.setFragmentTexture_atIndex(Some(&self.tiles), 0);
            encoder.setFragmentTexture_atIndex(Some(&self.indirection), 1);
            encoder.setFragmentTexture_atIndex(Some(&targets.textures[pass.read]), 2);
            encoder.setFragmentTexture_atIndex(Some(&self.mask_tiles), 3);
            encoder.setFragmentTexture_atIndex(Some(&self.mask_indirection), 4);
            encoder.setFragmentTexture_atIndex(Some(clip_texture), 5);
            encoder.drawPrimitives_vertexStart_vertexCount(MTLPrimitiveType::Triangle, 0, 3);
        }
        encoder.endEncoding();
        self.stats.passes += 1;
        Ok(true)
    }

    fn ensure_mask_pool(&mut self) -> Result<(), GpuError> {
        if self.mask_tiles_allocated {
            return Ok(());
        }
        self.mask_tiles = create_texture_array(
            &self.device,
            MTLPixelFormat::R8Unorm,
            256,
            256,
            self.mask_capacity,
            MTLTextureUsage::ShaderRead,
        )?;
        self.mask_tiles_allocated = true;
        Ok(())
    }

    fn prepare_layer_mask(
        &mut self,
        frame_ctx: &FrameContext<'_>,
        index: usize,
        layer: &LayerDesc,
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
        let Some((tx0, ty0, tx1, ty1)) =
            visible_mask_tiles(&frame_ctx.viewport, &mask, self.crop_preview)
        else {
            return Ok(MaskDrawParams::uniform(mask.effective_default()));
        };
        let mut needed = Vec::new();
        for ty in ty0..ty1 {
            for tx in tx0..tx1 {
                if let Some(block_id) = frame_ctx.source.mask_tile_block_id(index, tx, ty) {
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
                    let Some(tile) = frame_ctx.source.mask_tile(index, tx, ty) else {
                        continue;
                    };
                    if tile.width == 0
                        || tile.height == 0
                        || tile.pixels.len() < (tile.width * tile.height) as usize
                    {
                        continue;
                    }
                    upload_texture_slice(
                        &self.device,
                        frame_ctx.command_buffer,
                        SliceUpload {
                            texture: &self.mask_tiles,
                            slice,
                            width: tile.width,
                            height: tile.height,
                            bytes_per_pixel: 1,
                            pixels: tile.pixels,
                        },
                    )?;
                    self.stats.mask_tile_uploads += 1;
                    slice
                }
            };
            resident.insert((tx, ty), slice);
        }
        let map = indirection_map(tiles_x, tiles_y, |tx, ty| resident.get(&(tx, ty)).copied());
        self.upload_mask_indirection(
            frame_ctx.command_buffer,
            index as u32,
            &map,
            tiles_x,
            tiles_y,
        )?;
        Ok(MaskDrawParams::sampled(mask, index as u32))
    }

    fn upload_indirection(
        &mut self,
        command_buffer: &ProtocolObject<dyn MTLCommandBuffer>,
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
        if self.indirection_hashes.get(&layer) == Some(&hash) {
            return Ok(());
        }
        upload_texture_slice(
            &self.device,
            command_buffer,
            SliceUpload {
                texture: &self.indirection,
                slice: layer,
                width: MAX_TILES,
                height: MAX_TILES,
                bytes_per_pixel: 2,
                pixels: &bytes,
            },
        )?;
        self.indirection_hashes.insert(layer, hash);
        Ok(())
    }

    fn upload_mask_indirection(
        &mut self,
        command_buffer: &ProtocolObject<dyn MTLCommandBuffer>,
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
        upload_texture_slice(
            &self.device,
            command_buffer,
            SliceUpload {
                texture: &self.mask_indirection,
                slice: layer,
                width: MAX_TILES,
                height: MAX_TILES,
                bytes_per_pixel: 2,
                pixels: &bytes,
            },
        )?;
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

    fn store_below(
        &mut self,
        command_buffer: &ProtocolObject<dyn MTLCommandBuffer>,
        read: usize,
        key: Option<u64>,
    ) -> Result<(), GpuError> {
        let Some(key) = key else {
            return Ok(());
        };
        let Some(targets) = self.targets.as_ref() else {
            return Ok(());
        };
        if let Some(cache) = &mut self.below
            && cache.width == targets.width
            && cache.height == targets.height
        {
            copy_texture_2d(
                command_buffer,
                &targets.textures[read],
                &cache.texture,
                targets.width,
                targets.height,
            )?;
            cache.key = Some(key);
            self.stats.below_cache_stored = true;
            return Ok(());
        }
        let texture = create_texture_2d(
            &self.device,
            MTLPixelFormat::RGBA8Unorm,
            targets.width,
            targets.height,
            MTLTextureUsage::ShaderRead,
        )?;
        copy_texture_2d(
            command_buffer,
            &targets.textures[read],
            &texture,
            targets.width,
            targets.height,
        )?;
        self.below = Some(BelowCache {
            key: Some(key),
            width: targets.width,
            height: targets.height,
            texture,
        });
        self.stats.below_cache_stored = true;
        Ok(())
    }

    fn ensure_targets(&mut self, width: u32, height: u32) -> Result<(), GpuError> {
        if let Some(targets) = &self.targets
            && targets.width == width
            && targets.height == height
        {
            return Ok(());
        }
        self.targets = None;
        self.below = None;
        let usage = MTLTextureUsage::RenderTarget | MTLTextureUsage::ShaderRead;
        let t0 = create_texture_2d(
            &self.device,
            MTLPixelFormat::RGBA8Unorm,
            width,
            height,
            usage,
        )?;
        let t1 = create_texture_2d(
            &self.device,
            MTLPixelFormat::RGBA8Unorm,
            width,
            height,
            usage,
        )?;
        let clip_base_alpha =
            create_texture_2d(&self.device, MTLPixelFormat::R8Unorm, width, height, usage)?;
        self.targets = Some(Targets {
            width,
            height,
            textures: [t0, t1],
            clip_base_alpha,
        });
        Ok(())
    }

    fn clear_target(
        &self,
        command_buffer: &ProtocolObject<dyn MTLCommandBuffer>,
        index: usize,
    ) -> Result<(), GpuError> {
        let Some(targets) = self.targets.as_ref() else {
            return Ok(());
        };
        let pass_desc = make_clear_render_pass(&targets.textures[index]);
        let encoder = command_buffer
            .renderCommandEncoderWithDescriptor(&pass_desc)
            .ok_or_else(|| metal_err("clear_encoder", "command buffer returned nil encoder"))?;
        encoder.endEncoding();
        Ok(())
    }
}

fn create_texture_2d(
    device: &ProtocolObject<dyn MTLDevice>,
    pixel_format: MTLPixelFormat,
    width: u32,
    height: u32,
    usage: MTLTextureUsage,
) -> Result<Texture, GpuError> {
    if width == 0 || height == 0 {
        return Err(GpuError::TextureTooLarge { width, height });
    }
    let descriptor = MTLTextureDescriptor::new();
    descriptor.setTextureType(MTLTextureType::Type2D);
    descriptor.setPixelFormat(pixel_format);
    // SAFETY: Non-zero width, height, and mip level count validated above.
    unsafe {
        descriptor.setWidth(width as usize);
        descriptor.setHeight(height as usize);
        descriptor.setMipmapLevelCount(1);
    }
    descriptor.setStorageMode(MTLStorageMode::Private);
    descriptor.setUsage(usage);
    device.newTextureWithDescriptor(&descriptor).ok_or_else(|| {
        metal_err(
            "create_texture_2d",
            format!("failed to allocate {width}x{height}"),
        )
    })
}

fn create_texture_array(
    device: &ProtocolObject<dyn MTLDevice>,
    pixel_format: MTLPixelFormat,
    width: u32,
    height: u32,
    slices: u32,
    usage: MTLTextureUsage,
) -> Result<Texture, GpuError> {
    if width == 0 || height == 0 || slices == 0 {
        return Err(GpuError::TextureTooLarge { width, height });
    }
    let descriptor = MTLTextureDescriptor::new();
    descriptor.setTextureType(MTLTextureType::Type2DArray);
    descriptor.setPixelFormat(pixel_format);
    // SAFETY: Non-zero dimensions, mip count, and slice count validated above.
    unsafe {
        descriptor.setWidth(width as usize);
        descriptor.setHeight(height as usize);
        descriptor.setMipmapLevelCount(1);
        descriptor.setArrayLength(slices as usize);
    }
    descriptor.setStorageMode(MTLStorageMode::Private);
    descriptor.setUsage(usage);
    device.newTextureWithDescriptor(&descriptor).ok_or_else(|| {
        metal_err(
            "create_texture_array",
            format!("failed to allocate {width}x{height}x{slices}"),
        )
    })
}

fn make_clear_render_pass(
    texture: &ProtocolObject<dyn MTLTexture>,
) -> Retained<MTLRenderPassDescriptor> {
    let pass_desc = MTLRenderPassDescriptor::new();
    // SAFETY: Color attachment slot 0 is always valid on MTLRenderPassDescriptor.
    let attachment = unsafe { pass_desc.colorAttachments().objectAtIndexedSubscript(0) };
    attachment.setTexture(Some(texture));
    attachment.setLoadAction(MTLLoadAction::Clear);
    attachment.setStoreAction(MTLStoreAction::Store);
    attachment.setClearColor(MTLClearColor {
        red: 0.0,
        green: 0.0,
        blue: 0.0,
        alpha: 0.0,
    });
    pass_desc
}

fn make_clear_clip_base_render_pass(
    color_texture: &ProtocolObject<dyn MTLTexture>,
    clip_texture: &ProtocolObject<dyn MTLTexture>,
) -> Retained<MTLRenderPassDescriptor> {
    let pass_desc = make_clear_render_pass(color_texture);
    // SAFETY: Color attachment slot 1 is always valid on MTLRenderPassDescriptor.
    let attachment = unsafe { pass_desc.colorAttachments().objectAtIndexedSubscript(1) };
    attachment.setTexture(Some(clip_texture));
    attachment.setLoadAction(MTLLoadAction::Clear);
    attachment.setStoreAction(MTLStoreAction::Store);
    attachment.setClearColor(MTLClearColor {
        red: 0.0,
        green: 0.0,
        blue: 0.0,
        alpha: 0.0,
    });
    pass_desc
}

struct SliceUpload<'a> {
    texture: &'a ProtocolObject<dyn MTLTexture>,
    slice: u32,
    width: u32,
    height: u32,
    bytes_per_pixel: usize,
    pixels: &'a [u8],
}

fn upload_texture_slice(
    device: &ProtocolObject<dyn MTLDevice>,
    command_buffer: &ProtocolObject<dyn MTLCommandBuffer>,
    upload: SliceUpload<'_>,
) -> Result<(), GpuError> {
    let row_bytes = (upload.width as usize)
        .checked_mul(upload.bytes_per_pixel)
        .ok_or_else(|| metal_err("upload_slice", "row byte overflow"))?;
    let expected = row_bytes
        .checked_mul(upload.height as usize)
        .ok_or_else(|| metal_err("upload_slice", "image byte overflow"))?;
    if upload.pixels.len() < expected {
        return Err(metal_err(
            "upload_slice",
            "source slice shorter than region",
        ));
    }
    let stride = row_bytes.next_multiple_of(BUFFER_ROW_ALIGNMENT);
    let buffer_len = stride
        .checked_mul(upload.height as usize)
        .ok_or_else(|| metal_err("upload_slice", "staging buffer overflow"))?;
    let staging = device
        .newBufferWithLength_options(buffer_len, MTLResourceOptions::StorageModeShared)
        .ok_or_else(|| metal_err("upload_slice", "failed to allocate shared staging buffer"))?;
    let dest = staging.contents().as_ptr().cast::<u8>();
    for row in 0..upload.height as usize {
        let src_offset = row * row_bytes;
        let dst_offset = row * stride;
        // SAFETY: `staging` is `stride * height` writable bytes and `pixels` has at least `row_bytes * height` bytes.
        unsafe {
            std::ptr::copy_nonoverlapping(
                upload.pixels.as_ptr().add(src_offset),
                dest.add(dst_offset),
                row_bytes,
            );
        }
    }
    let blit = command_buffer
        .blitCommandEncoder()
        .ok_or_else(|| metal_err("upload_slice", "command buffer returned nil blit encoder"))?;
    // SAFETY: Staging buffer covers `stride * height` bytes and destination region lies within the slice.
    unsafe {
        blit.copyFromBuffer_sourceOffset_sourceBytesPerRow_sourceBytesPerImage_sourceSize_toTexture_destinationSlice_destinationLevel_destinationOrigin_options(
            &staging,
            0,
            stride,
            buffer_len,
            MTLSize {
                width: upload.width as usize,
                height: upload.height as usize,
                depth: 1,
            },
            upload.texture,
            upload.slice as usize,
            0,
            MTLOrigin { x: 0, y: 0, z: 0 },
            MTLBlitOption::None,
        );
    }
    blit.endEncoding();
    Ok(())
}

fn copy_texture_2d(
    command_buffer: &ProtocolObject<dyn MTLCommandBuffer>,
    source: &ProtocolObject<dyn MTLTexture>,
    destination: &ProtocolObject<dyn MTLTexture>,
    width: u32,
    height: u32,
) -> Result<(), GpuError> {
    let blit = command_buffer
        .blitCommandEncoder()
        .ok_or_else(|| metal_err("copy_texture", "command buffer returned nil blit encoder"))?;
    // SAFETY: Both textures share identical `width x height` dimensions on the same device.
    unsafe {
        blit.copyFromTexture_sourceSlice_sourceLevel_sourceOrigin_sourceSize_toTexture_destinationSlice_destinationLevel_destinationOrigin(
            source,
            0,
            0,
            MTLOrigin { x: 0, y: 0, z: 0 },
            MTLSize {
                width: width as usize,
                height: height as usize,
                depth: 1,
            },
            destination,
            0,
            0,
            MTLOrigin { x: 0, y: 0, z: 0 },
        );
    }
    blit.endEncoding();
    Ok(())
}

fn effective_layer_lod(_layer: &LayerDesc, viewport_lod: u32) -> u32 {
    viewport_lod
}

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

fn read_texture(
    device: &ProtocolObject<dyn MTLDevice>,
    command_queue: &ProtocolObject<dyn MTLCommandQueue>,
    texture: &ProtocolObject<dyn MTLTexture>,
    width: u32,
    height: u32,
) -> Option<Vec<u8>> {
    autoreleasepool(|_| {
        let row_bytes = (width as usize).checked_mul(4)?;
        let stride = row_bytes.next_multiple_of(BUFFER_ROW_ALIGNMENT);
        let byte_len = stride.checked_mul(height as usize)?;
        let staging =
            device.newBufferWithLength_options(byte_len, MTLResourceOptions::StorageModeShared)?;
        let command_buffer = command_queue.commandBuffer()?;
        let blit = command_buffer.blitCommandEncoder()?;
        // SAFETY: `staging` is `stride * height` bytes in shared storage and `texture` is `width x height` RGBA8.
        unsafe {
            blit.copyFromTexture_sourceSlice_sourceLevel_sourceOrigin_sourceSize_toBuffer_destinationOffset_destinationBytesPerRow_destinationBytesPerImage(
                texture,
                0,
                0,
                MTLOrigin { x: 0, y: 0, z: 0 },
                MTLSize {
                    width: width as usize,
                    height: height as usize,
                    depth: 1,
                },
                &staging,
                0,
                stride,
                byte_len,
            );
        }
        blit.endEncoding();
        command_buffer.commit();
        command_buffer.waitUntilCompleted();
        if command_buffer.status() != MTLCommandBufferStatus::Completed {
            return None;
        }
        // SAFETY: Command buffer completed and `staging` holds `byte_len` readable bytes.
        let mapped = unsafe {
            std::slice::from_raw_parts(staging.contents().as_ptr().cast::<u8>(), byte_len)
        };
        let mut out = Vec::with_capacity(row_bytes * height as usize);
        for row in mapped.chunks_exact(stride).take(height as usize) {
            out.extend_from_slice(&row[..row_bytes]);
        }
        Some(out)
    })
}

#[cfg(feature = "test-support")]
pub fn create_test_device() -> Option<(Device, CommandQueue)> {
    let device = MTLCreateSystemDefaultDevice()?;
    let command_queue = device.newCommandQueue()?;
    Some((device, command_queue))
}

#[cfg(feature = "test-support")]
impl GpuBackend {
    /// Test-only: the presented texture as row-major RGBA8.
    pub fn read_presented_rgba(&self, presented: &PresentedTexture) -> Option<Vec<u8>> {
        read_texture(
            &self.device,
            &self.command_queue,
            &presented.texture,
            presented.width,
            presented.height,
        )
    }
}

#[cfg(test)]
mod tests;
