//! Linux `wgpu` viewport backend (100% safe Rust).
//!
//! Borrows the host window's `Arc<wgpu::Device>` and `Arc<wgpu::Queue>` without
//! creating a swapchain or presenting. Runs fragment-only render-to-texture
//! passes compatible with both Vulkan and downlevel OpenGL 3.3 / GLES 3.0.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::num::NonZeroU64;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll, Wake, Waker};
use std::time::{Duration, Instant};

use crate::clipping::{
    LayerClipPlan, MASK_MODE_NONE, MASK_MODE_SAMPLED, MASK_MODE_UNIFORM, resolve_clip_plan,
    safe_below_cache_active, visible_mask_tiles,
};
use crate::frame::{CropPreview, FrameSource, GpuLayerMask, LayerDesc, Viewport};
use crate::lod::{PRELOAD_LOD, mip_dim, select_lod};
use crate::self_test::{CanaryFixture, canary_viewport, verify_canary_rgba};
use crate::shader_wgsl::{
    BLIT_ENTRY, COMPOSITE_CLIP_BASE_ENTRY, COMPOSITE_ENTRY, COMPOSITE_PARAMS_BYTES, VERTEX_ENTRY,
    blit_wgsl, composite_wgsl,
};
use crate::tile_pool::{Resident, TileKey, TilePool, indirection_map, pool_capacity_for_limits};

/// Largest viewport texture this backend creates (further clamped to device limits).
pub const MAX_TEXTURE_DIM: u32 = 8192;
/// Maximum indirection slices (further clamped to device limits).
pub const MAX_LAYERS: u32 = 256;
/// Indirection map edge: one entry per LOD 0 tile of a 16K document.
pub const MAX_TILES: u32 = 64;

const COLD_UPLOAD_CAP: Duration = Duration::from_millis(50);
const PREFERRED_POOL_CAPACITY: u32 = 512;
const PREFERRED_MASK_POOL_CAPACITY: u32 = 256;
const READBACK_TIMEOUT: Duration = Duration::from_secs(10);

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
    Wgpu {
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
            GpuError::Wgpu { operation, message } => write!(f, "{operation} failed: {message}"),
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
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    width: u32,
    height: u32,
    generation: u64,
}

impl PresentedTexture {
    pub fn view(&self) -> &wgpu::TextureView {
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

    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn texture(&self) -> &wgpu::Texture {
        &self.texture
    }
}

struct Targets {
    width: u32,
    height: u32,
    textures: [wgpu::Texture; 2],
    views: [wgpu::TextureView; 2],
    _clip_base_alpha: wgpu::Texture,
    clip_base_alpha_view: wgpu::TextureView,
    bind_groups: [wgpu::BindGroup; 2],
    clip_base_bind_groups: [wgpu::BindGroup; 2],
    blit_bind_groups: [wgpu::BindGroup; 2],
}

struct BelowCache {
    key: Option<u64>,
    width: u32,
    height: u32,
    texture: wgpu::Texture,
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

struct ThreadParker(std::thread::Thread);

impl Wake for ThreadParker {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        self.0.unpark();
    }
}

fn block_on<F: Future>(future: F) -> F::Output {
    let waker = Waker::from(Arc::new(ThreadParker(std::thread::current())));
    let mut context = Context::from_waker(&waker);
    let mut future = std::pin::pin!(future);
    loop {
        match Pin::as_mut(&mut future).poll(&mut context) {
            Poll::Ready(output) => return output,
            Poll::Pending => std::thread::park(),
        }
    }
}

/// Recording context for one frame's GPU passes, flushing only on slice eviction collisions.
struct FrameEncoder {
    encoder: wgpu::CommandEncoder,
    uniform_slot: u32,
    slices_in_flight: HashSet<u32>,
    mask_slices_in_flight: HashSet<u32>,
}

impl FrameEncoder {
    fn new(device: &wgpu::Device) -> Self {
        Self {
            encoder: create_encoder(device),
            uniform_slot: 0,
            slices_in_flight: HashSet::new(),
            mask_slices_in_flight: HashSet::new(),
        }
    }

    fn flush(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) {
        let finished = std::mem::replace(&mut self.encoder, create_encoder(device)).finish();
        let _ = queue.submit([finished]);
        self.uniform_slot = 0;
        self.slices_in_flight.clear();
        self.mask_slices_in_flight.clear();
    }

    fn submit(self, queue: &wgpu::Queue) -> Option<wgpu::SubmissionIndex> {
        queue.submit([self.encoder.finish()])
    }
}

fn create_encoder(device: &wgpu::Device) -> wgpu::CommandEncoder {
    device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("photrez_gpu_frame"),
    })
}

/// The Linux `wgpu` viewport backend for one window.
pub struct GpuBackend {
    device: Arc<wgpu::Device>,
    queue: Arc<wgpu::Queue>,
    generation: u64,
    capacity: u32,
    mask_capacity: u32,
    max_texture_dim: u32,
    max_layers: u32,
    uniform_stride: u64,

    tiles: wgpu::Texture,
    tiles_view: wgpu::TextureView,
    indirection: wgpu::Texture,
    indirection_view: wgpu::TextureView,
    indirection_hashes: HashMap<u32, u64>,
    pool: TilePool,
    mask_tiles: wgpu::Texture,
    mask_tiles_view: wgpu::TextureView,
    mask_tiles_allocated: bool,
    mask_indirection: wgpu::Texture,
    mask_indirection_view: wgpu::TextureView,
    mask_indirection_hashes: HashMap<u32, u64>,
    mask_pool: TilePool,
    _dummy_clip_alpha: wgpu::Texture,
    dummy_clip_alpha_view: wgpu::TextureView,
    last_resident: HashMap<(u64, u32, u32, u32), TileKey>,
    layer_dims: HashMap<u64, (u32, u32)>,
    crop_preview: CropPreview,

    composite_buffer: wgpu::Buffer,
    composite_bind_group_layout: wgpu::BindGroupLayout,
    composite_pipeline: wgpu::RenderPipeline,
    clip_base_pipeline: wgpu::RenderPipeline,

    blit_shader: wgpu::ShaderModule,
    blit_bind_group_layout: wgpu::BindGroupLayout,
    blit_pipeline_layout: wgpu::PipelineLayout,
    blit_pipelines: HashMap<wgpu::TextureFormat, wgpu::RenderPipeline>,

    targets: Option<Targets>,
    below: Option<BelowCache>,
    upload_budget: Duration,
    cold_upload_cap: Duration,
    fail_after: Option<u64>,
    frames: u64,
    stats: FrameStats,
}

impl GpuBackend {
    /// Build the backend on the host window's device and run the 16x16 startup self-test.
    pub fn new(
        device: Arc<wgpu::Device>,
        queue: Arc<wgpu::Queue>,
        generation: u64,
    ) -> Result<Self, GpuError> {
        let mut backend = Self::new_untested(device, queue, generation)?;
        backend.run_startup_self_test()?;
        Ok(backend)
    }

    fn new_untested(
        device: Arc<wgpu::Device>,
        queue: Arc<wgpu::Queue>,
        generation: u64,
    ) -> Result<Self, GpuError> {
        let limits = device.limits();
        if limits.max_texture_dimension_2d < 256 || limits.max_texture_array_layers < 2 {
            return Err(GpuError::DeviceUnavailable);
        }
        let max_texture_dim = MAX_TEXTURE_DIM.min(limits.max_texture_dimension_2d);
        let max_layers = MAX_LAYERS.min(limits.max_texture_array_layers);
        let capacity =
            pool_capacity_for_limits(limits.max_texture_array_layers, PREFERRED_POOL_CAPACITY);
        let mask_capacity = pool_capacity_for_limits(
            limits.max_texture_array_layers,
            PREFERRED_MASK_POOL_CAPACITY,
        );
        let alignment = u64::from(limits.min_uniform_buffer_offset_alignment.max(16));
        let uniform_stride = COMPOSITE_PARAMS_BYTES.next_multiple_of(alignment);
        let buffer_size = uniform_stride * u64::from(max_layers);
        if buffer_size > limits.max_buffer_size
            || COMPOSITE_PARAMS_BYTES > limits.max_uniform_buffer_binding_size
            || limits.max_color_attachments < 2
        {
            return Err(GpuError::DeviceUnavailable);
        }

        let validation_scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let oom_scope = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);

        let composite_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("photrez_composite_wgsl"),
            source: wgpu::ShaderSource::Wgsl(Cow::Owned(composite_wgsl())),
        });
        let blit_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("photrez_blit_wgsl"),
            source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(blit_wgsl())),
        });

        let composite_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("photrez_composite_layout"),
                entries: &[
                    wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Uniform,
                            has_dynamic_offset: true,
                            min_binding_size: NonZeroU64::new(COMPOSITE_PARAMS_BYTES),
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 1,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: false },
                            view_dimension: wgpu::TextureViewDimension::D2Array,
                            multisampled: false,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 2,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Uint,
                            view_dimension: wgpu::TextureViewDimension::D2Array,
                            multisampled: false,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 3,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: false },
                            view_dimension: wgpu::TextureViewDimension::D2,
                            multisampled: false,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 4,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: false },
                            view_dimension: wgpu::TextureViewDimension::D2Array,
                            multisampled: false,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 5,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Uint,
                            view_dimension: wgpu::TextureViewDimension::D2Array,
                            multisampled: false,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 6,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: false },
                            view_dimension: wgpu::TextureViewDimension::D2,
                            multisampled: false,
                        },
                        count: None,
                    },
                ],
            });

        let composite_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("photrez_composite_pipeline_layout"),
                bind_group_layouts: &[Some(&composite_bind_group_layout)],
                immediate_size: 0,
            });

        let primitive = wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            strip_index_format: None,
            front_face: wgpu::FrontFace::Ccw,
            cull_mode: None,
            polygon_mode: wgpu::PolygonMode::Fill,
            unclipped_depth: false,
            conservative: false,
        };
        let composite_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("photrez_composite_pipeline"),
            layout: Some(&composite_pipeline_layout),
            vertex: wgpu::VertexState {
                module: &composite_shader,
                entry_point: Some(VERTEX_ENTRY),
                buffers: &[],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &composite_shader,
                entry_point: Some(COMPOSITE_ENTRY),
                targets: &[Some(wgpu::ColorTargetState {
                    format: wgpu::TextureFormat::Rgba8Unorm,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive,
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        let clip_base_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("photrez_composite_clip_base_pipeline"),
            layout: Some(&composite_pipeline_layout),
            vertex: wgpu::VertexState {
                module: &composite_shader,
                entry_point: Some(VERTEX_ENTRY),
                buffers: &[],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &composite_shader,
                entry_point: Some(COMPOSITE_CLIP_BASE_ENTRY),
                targets: &[
                    Some(wgpu::ColorTargetState {
                        format: wgpu::TextureFormat::Rgba8Unorm,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    }),
                    Some(wgpu::ColorTargetState {
                        format: wgpu::TextureFormat::R8Unorm,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    }),
                ],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive,
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });

        let blit_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("photrez_blit_layout"),
                entries: &[wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                }],
            });

        let blit_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("photrez_blit_pipeline_layout"),
            bind_group_layouts: &[Some(&blit_bind_group_layout)],
            immediate_size: 0,
        });

        let composite_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("photrez_composite_params"),
            size: buffer_size,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let (tiles, tiles_view) = create_tile_array(&device, capacity);
        let (indirection, indirection_view) = create_indirection(&device, max_layers);
        let (mask_tiles, mask_tiles_view) = create_mask_tile_array(&device, 1, 1);
        let (mask_indirection, mask_indirection_view) = create_indirection(&device, max_layers);
        let (dummy_clip_alpha, dummy_clip_alpha_view) = create_dummy_r8_texture(&device);

        let oom_error = block_on(oom_scope.pop());
        let validation_error = block_on(validation_scope.pop());
        if let Some(error) = oom_error.or(validation_error) {
            return Err(GpuError::ShaderCompile(error.to_string()));
        }

        Ok(Self {
            device,
            queue,
            generation,
            capacity,
            mask_capacity,
            max_texture_dim,
            max_layers,
            uniform_stride,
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
            dummy_clip_alpha_view,
            last_resident: HashMap::new(),
            layer_dims: HashMap::new(),
            crop_preview: CropPreview::default(),
            composite_buffer,
            composite_bind_group_layout,
            composite_pipeline,
            clip_base_pipeline,
            blit_shader,
            blit_bind_group_layout,
            blit_pipeline_layout,
            blit_pipelines: HashMap::new(),
            targets: None,
            below: None,
            upload_budget: Duration::from_millis(2),
            cold_upload_cap: COLD_UPLOAD_CAP,
            fail_after: crate::fail_after_from_env(),
            frames: 0,
            stats: FrameStats::default(),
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
                &self.queue,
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
        if self.mask_tiles_allocated {
            let (mask_tiles, mask_tiles_view) = create_mask_tile_array(&self.device, 1, 1);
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

    /// Composite one frame into internal `Rgba8Unorm` ping-pong targets.
    pub fn compose(
        &mut self,
        source: &dyn FrameSource,
        viewport: Viewport,
        active_layer: Option<usize>,
    ) -> Result<PresentedTexture, GpuError> {
        let (read, encoder) = self.compose_internal(source, viewport, active_layer)?;
        let _ = encoder.submit(&self.queue);
        let targets = self.targets.as_ref().ok_or(GpuError::DeviceUnavailable)?;
        Ok(PresentedTexture {
            texture: targets.textures[read].clone(),
            view: targets.views[read].clone(),
            width: targets.width,
            height: targets.height,
            generation: self.generation,
        })
    }

    /// Composite one frame and blit the result into a host dynamic texture view in one submit.
    pub fn compose_into(
        &mut self,
        source: &dyn FrameSource,
        viewport: Viewport,
        active_layer: Option<usize>,
        target_view: &wgpu::TextureView,
        target_format: wgpu::TextureFormat,
    ) -> Result<(), GpuError> {
        let (read, mut encoder) = self.compose_internal(source, viewport, active_layer)?;
        self.ensure_blit_pipeline(target_format);
        let pipeline = self
            .blit_pipelines
            .get(&target_format)
            .ok_or(GpuError::DeviceUnavailable)?;
        let targets = self.targets.as_ref().ok_or(GpuError::DeviceUnavailable)?;
        {
            let mut pass = encoder
                .encoder
                .begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("photrez_blit_pass"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: target_view,
                        resolve_target: None,
                        depth_slice: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    ..Default::default()
                });
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &targets.blit_bind_groups[read], &[]);
            pass.draw(0..3, 0..1);
        }
        let _ = encoder.submit(&self.queue);
        Ok(())
    }

    fn ensure_blit_pipeline(&mut self, format: wgpu::TextureFormat) {
        if self.blit_pipelines.contains_key(&format) {
            return;
        }
        let pipeline = self
            .device
            .create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("photrez_blit_pipeline"),
                layout: Some(&self.blit_pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &self.blit_shader,
                    entry_point: Some(VERTEX_ENTRY),
                    buffers: &[],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &self.blit_shader,
                    entry_point: Some(BLIT_ENTRY),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                }),
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    strip_index_format: None,
                    front_face: wgpu::FrontFace::Ccw,
                    cull_mode: None,
                    polygon_mode: wgpu::PolygonMode::Fill,
                    unclipped_depth: false,
                    conservative: false,
                },
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            });
        self.blit_pipelines.insert(format, pipeline);
    }

    fn compose_internal(
        &mut self,
        source: &dyn FrameSource,
        viewport: Viewport,
        active_layer: Option<usize>,
    ) -> Result<(usize, FrameEncoder), GpuError> {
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
        self.ensure_targets(viewport.texture_width, viewport.texture_height);
        self.stats = FrameStats::default();
        let start = Instant::now();
        let mut frame_encoder = FrameEncoder::new(&self.device);

        self.preload(source, lod, viewport, start, &mut frame_encoder);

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
                    frame_encoder.encoder.copy_texture_to_texture(
                        cache.texture.as_image_copy(),
                        targets.textures[read].as_image_copy(),
                        wgpu::Extent3d {
                            width: targets.width,
                            height: targets.height,
                            depth_or_array_layers: 1,
                        },
                    );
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
            self.clear_target(&mut frame_encoder.encoder, read);
        }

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
                    &mut frame_encoder,
                ) {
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
            if active > 0 && index + 1 == active && !self.stats.uploads_deferred {
                self.store_below(&mut frame_encoder.encoder, read, below_key);
            }
        }
        self.stats.tiles_resident = self.pool.len() as u32;
        self.stats.tile_evictions = self.pool.evictions();
        self.stats.mask_tiles_resident = self.mask_pool.len() as u32;
        self.prune_last_resident();

        if let Some(error) = draw_error {
            // Invalidate any below-layer cache key recorded for an unsubmitted copy.
            if let Some(cache) = &mut self.below {
                cache.key = None;
            }
            return Err(error);
        }
        Ok((read, frame_encoder))
    }

    fn preload(
        &mut self,
        source: &dyn FrameSource,
        active_lod: u32,
        viewport: Viewport,
        start: Instant,
        frame_encoder: &mut FrameEncoder,
    ) {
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
                    self.stream_coarse_tile(
                        source,
                        index,
                        &layer,
                        PRELOAD_LOD,
                        tx,
                        ty,
                        start,
                        frame_encoder,
                    );
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)] // tile address plus frame clock and encoder
    fn stream_coarse_tile(
        &mut self,
        source: &dyn FrameSource,
        index: usize,
        layer: &LayerDesc,
        lod: u32,
        tx: u32,
        ty: u32,
        start: Instant,
        frame_encoder: &mut FrameEncoder,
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
            let budget = if last_resident.is_some() {
                self.upload_budget
            } else {
                self.upload_budget.max(self.cold_upload_cap)
            };
            start.checked_add(budget)
        };
        let tile = crate::mips::assemble(source, index, layer, lod, tx, ty, deadline)?;
        if !tile.complete {
            self.stats.uploads_deferred = true;
            if last_resident.is_some() {
                self.touch_last_resident(address);
                return last_resident;
            }
            return None;
        }
        if !tile.has_content {
            self.last_resident.remove(&address);
            return None;
        }
        let slice = match self.pool.acquire(key)? {
            Resident::Hit(slice) => slice,
            Resident::Upload(slice) => {
                // Flush pending draws before overwriting a slice referenced earlier in this frame.
                if frame_encoder.slices_in_flight.contains(&slice) {
                    frame_encoder.flush(&self.device, &self.queue);
                }
                self.queue.write_texture(
                    wgpu::TexelCopyTextureInfo {
                        texture: &self.tiles,
                        mip_level: 0,
                        origin: wgpu::Origin3d {
                            x: 0,
                            y: 0,
                            z: slice,
                        },
                        aspect: wgpu::TextureAspect::All,
                    },
                    &tile.pixels,
                    wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(tile.width * 4),
                        rows_per_image: Some(tile.height),
                    },
                    wgpu::Extent3d {
                        width: tile.width,
                        height: tile.height,
                        depth_or_array_layers: 1,
                    },
                );
                self.stats.tile_uploads += 1;
                slice
            }
        };
        self.last_resident.insert(address, key);
        Some(slice)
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

    #[allow(clippy::too_many_arguments)] // pass geometry, clip plan, ping-pong targets, and frame encoder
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
        frame_encoder: &mut FrameEncoder,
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
            );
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
                    self.stream_coarse_tile(source, index, layer, lod, tx, ty, start, frame_encoder)
                {
                    resident.insert((tx, ty), slice);
                }
            }
        }
        let map = indirection_map(coarse_x, coarse_y, |tx, ty| {
            resident.get(&(tx, ty)).copied()
        });
        self.upload_indirection(index as u32, &map, coarse_x, coarse_y);

        let (mask_params, mask_slices) =
            self.prepare_layer_mask(source, index, layer, viewport, frame_encoder)?;

        if frame_encoder.uniform_slot >= self.max_layers {
            frame_encoder.flush(&self.device, &self.queue);
        }
        // Register slices after all pre-draw flushes so later layers cannot overwrite pending inputs.
        for &slice in resident.values() {
            frame_encoder.slices_in_flight.insert(slice);
        }
        for slice in mask_slices {
            frame_encoder.mask_slices_in_flight.insert(slice);
        }
        let dynamic_offset = u64::from(frame_encoder.uniform_slot) * self.uniform_stride;
        let dynamic_offset_u32 =
            u32::try_from(dynamic_offset).map_err(|_| GpuError::DeviceUnavailable)?;
        frame_encoder.uniform_slot += 1;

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
        self.queue
            .write_buffer(&self.composite_buffer, dynamic_offset, &packer.bytes);

        let targets = self.targets.as_ref().ok_or(GpuError::DeviceUnavailable)?;
        if layer_plan.record_base_alpha {
            let mut pass = frame_encoder
                .encoder
                .begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("photrez_composite_clip_base_pass"),
                    color_attachments: &[
                        Some(wgpu::RenderPassColorAttachment {
                            view: &targets.views[write],
                            resolve_target: None,
                            depth_slice: None,
                            ops: wgpu::Operations {
                                load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                                store: wgpu::StoreOp::Store,
                            },
                        }),
                        Some(wgpu::RenderPassColorAttachment {
                            view: &targets.clip_base_alpha_view,
                            resolve_target: None,
                            depth_slice: None,
                            ops: wgpu::Operations {
                                load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                                store: wgpu::StoreOp::Store,
                            },
                        }),
                    ],
                    ..Default::default()
                });
            pass.set_pipeline(&self.clip_base_pipeline);
            pass.set_bind_group(
                0,
                &targets.clip_base_bind_groups[read],
                &[dynamic_offset_u32],
            );
            pass.draw(0..3, 0..1);
        } else {
            let mut pass = frame_encoder
                .encoder
                .begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("photrez_composite_pass"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &targets.views[write],
                        resolve_target: None,
                        depth_slice: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    ..Default::default()
                });
            pass.set_pipeline(&self.composite_pipeline);
            pass.set_bind_group(0, &targets.bind_groups[read], &[dynamic_offset_u32]);
            pass.draw(0..3, 0..1);
        }
        self.stats.passes += 1;
        Ok(true)
    }

    fn ensure_mask_pool(&mut self) {
        if self.mask_tiles_allocated {
            return;
        }
        let (mask_tiles, mask_tiles_view) =
            create_mask_tile_array(&self.device, 256, self.mask_capacity);
        self.mask_tiles = mask_tiles;
        self.mask_tiles_view = mask_tiles_view;
        self.mask_tiles_allocated = true;
        self.rebuild_target_bind_groups();
    }

    fn prepare_layer_mask(
        &mut self,
        source: &dyn FrameSource,
        index: usize,
        layer: &LayerDesc,
        viewport: Viewport,
        frame_encoder: &mut FrameEncoder,
    ) -> Result<(MaskDrawParams, Vec<u32>), GpuError> {
        let Some(mask) = layer.mask else {
            return Ok((MaskDrawParams::none(), Vec::new()));
        };
        if mask.is_identity() {
            return Ok((MaskDrawParams::none(), Vec::new()));
        }
        if mask.is_uniform {
            return Ok((
                MaskDrawParams::uniform(mask.effective_default()),
                Vec::new(),
            ));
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
            return Ok((
                MaskDrawParams::uniform(mask.effective_default()),
                Vec::new(),
            ));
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
            return Ok((
                MaskDrawParams::uniform(mask.effective_default()),
                Vec::new(),
            ));
        }
        if needed.len() as u64 > u64::from(self.mask_pool.capacity()) {
            return Err(GpuError::NoTextureBudget);
        }
        self.ensure_mask_pool();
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
                    if frame_encoder.mask_slices_in_flight.contains(&slice) {
                        frame_encoder.flush(&self.device, &self.queue);
                    }
                    let Some(tile) = source.mask_tile(index, tx, ty) else {
                        continue;
                    };
                    if tile.width == 0
                        || tile.height == 0
                        || tile.pixels.len() < (tile.width * tile.height) as usize
                    {
                        continue;
                    }
                    self.queue.write_texture(
                        wgpu::TexelCopyTextureInfo {
                            texture: &self.mask_tiles,
                            mip_level: 0,
                            origin: wgpu::Origin3d {
                                x: 0,
                                y: 0,
                                z: slice,
                            },
                            aspect: wgpu::TextureAspect::All,
                        },
                        &tile.pixels[..(tile.width * tile.height) as usize],
                        wgpu::TexelCopyBufferLayout {
                            offset: 0,
                            bytes_per_row: Some(tile.width),
                            rows_per_image: Some(tile.height),
                        },
                        wgpu::Extent3d {
                            width: tile.width,
                            height: tile.height,
                            depth_or_array_layers: 1,
                        },
                    );
                    self.stats.mask_tile_uploads += 1;
                    slice
                }
            };
            resident.insert((tx, ty), slice);
        }
        let mask_slices: Vec<u32> = resident.values().copied().collect();
        let map = indirection_map(tiles_x, tiles_y, |tx, ty| resident.get(&(tx, ty)).copied());
        self.upload_mask_indirection(index as u32, &map, tiles_x, tiles_y);
        Ok((MaskDrawParams::sampled(mask, index as u32), mask_slices))
    }

    fn upload_indirection(&mut self, layer: u32, map: &[u16], tiles_x: u32, tiles_y: u32) {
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
            return;
        }
        self.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.indirection,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: 0,
                    y: 0,
                    z: layer,
                },
                aspect: wgpu::TextureAspect::All,
            },
            &bytes,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(MAX_TILES * 2),
                rows_per_image: Some(MAX_TILES),
            },
            wgpu::Extent3d {
                width: MAX_TILES,
                height: MAX_TILES,
                depth_or_array_layers: 1,
            },
        );
        self.indirection_hashes.insert(layer, hash);
    }

    fn upload_mask_indirection(&mut self, layer: u32, map: &[u16], tiles_x: u32, tiles_y: u32) {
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
            return;
        }
        self.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.mask_indirection,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: 0,
                    y: 0,
                    z: layer,
                },
                aspect: wgpu::TextureAspect::All,
            },
            &bytes,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(MAX_TILES * 2),
                rows_per_image: Some(MAX_TILES),
            },
            wgpu::Extent3d {
                width: MAX_TILES,
                height: MAX_TILES,
                depth_or_array_layers: 1,
            },
        );
        self.mask_indirection_hashes.insert(layer, hash);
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

    fn store_below(&mut self, encoder: &mut wgpu::CommandEncoder, read: usize, key: Option<u64>) {
        let Some(key) = key else {
            return;
        };
        let Some(targets) = self.targets.as_ref() else {
            return;
        };
        let extent = wgpu::Extent3d {
            width: targets.width,
            height: targets.height,
            depth_or_array_layers: 1,
        };
        if let Some(cache) = &mut self.below
            && cache.width == targets.width
            && cache.height == targets.height
        {
            encoder.copy_texture_to_texture(
                targets.textures[read].as_image_copy(),
                cache.texture.as_image_copy(),
                extent,
            );
            cache.key = Some(key);
            self.stats.below_cache_stored = true;
            return;
        }
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("photrez_below_cache"),
            size: extent,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: Some(wgpu::TextureViewDimension::D2),
        });
        encoder.copy_texture_to_texture(
            targets.textures[read].as_image_copy(),
            texture.as_image_copy(),
            extent,
        );
        self.below = Some(BelowCache {
            key: Some(key),
            width: targets.width,
            height: targets.height,
            texture,
        });
        self.stats.below_cache_stored = true;
    }

    fn create_composite_bind_group(
        &self,
        destination_view: &wgpu::TextureView,
        clip_alpha_view: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("photrez_composite_bind_group"),
            layout: &self.composite_bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &self.composite_buffer,
                        offset: 0,
                        size: NonZeroU64::new(COMPOSITE_PARAMS_BYTES),
                    }),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&self.tiles_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&self.indirection_view),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(destination_view),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(&self.mask_tiles_view),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: wgpu::BindingResource::TextureView(&self.mask_indirection_view),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: wgpu::BindingResource::TextureView(clip_alpha_view),
                },
            ],
        })
    }

    fn rebuild_target_bind_groups(&mut self) {
        let Some(targets) = self.targets.as_ref() else {
            return;
        };
        let bg0 =
            self.create_composite_bind_group(&targets.views[0], &targets.clip_base_alpha_view);
        let bg1 =
            self.create_composite_bind_group(&targets.views[1], &targets.clip_base_alpha_view);
        let clip_bg0 =
            self.create_composite_bind_group(&targets.views[0], &self.dummy_clip_alpha_view);
        let clip_bg1 =
            self.create_composite_bind_group(&targets.views[1], &self.dummy_clip_alpha_view);
        if let Some(targets) = self.targets.as_mut() {
            targets.bind_groups = [bg0, bg1];
            targets.clip_base_bind_groups = [clip_bg0, clip_bg1];
        }
    }

    fn ensure_targets(&mut self, width: u32, height: u32) {
        if let Some(targets) = &self.targets
            && targets.width == width
            && targets.height == height
        {
            return;
        }
        self.targets = None;
        self.below = None;
        let extent = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        let clip_base_alpha = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("photrez_clip_base_alpha"),
            size: extent,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: Some(wgpu::TextureViewDimension::D2),
        });
        let clip_base_alpha_view = clip_base_alpha.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D2),
            ..Default::default()
        });
        let make_target = |label: &'static str| {
            let texture = self.device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: extent,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::COPY_SRC
                    | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
                texture_binding_view_dimension: Some(wgpu::TextureViewDimension::D2),
            });
            let view = texture.create_view(&wgpu::TextureViewDescriptor {
                dimension: Some(wgpu::TextureViewDimension::D2),
                ..Default::default()
            });
            let bind_group = self.create_composite_bind_group(&view, &clip_base_alpha_view);
            let clip_base_bind_group =
                self.create_composite_bind_group(&view, &self.dummy_clip_alpha_view);
            let blit_bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("photrez_blit_bind_group"),
                layout: &self.blit_bind_group_layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                }],
            });
            (
                texture,
                view,
                bind_group,
                clip_base_bind_group,
                blit_bind_group,
            )
        };
        let (t0, v0, bg0, clip_bg0, blit0) = make_target("photrez_target_0");
        let (t1, v1, bg1, clip_bg1, blit1) = make_target("photrez_target_1");
        self.targets = Some(Targets {
            width,
            height,
            textures: [t0, t1],
            views: [v0, v1],
            _clip_base_alpha: clip_base_alpha,
            clip_base_alpha_view,
            bind_groups: [bg0, bg1],
            clip_base_bind_groups: [clip_bg0, clip_bg1],
            blit_bind_groups: [blit0, blit1],
        });
    }

    fn clear_target(&self, encoder: &mut wgpu::CommandEncoder, index: usize) {
        let Some(targets) = self.targets.as_ref() else {
            return;
        };
        let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("photrez_clear_target"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &targets.views[index],
                resolve_target: None,
                depth_slice: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
    }
}

fn create_tile_array(device: &wgpu::Device, slices: u32) -> (wgpu::Texture, wgpu::TextureView) {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("photrez_tile_pool"),
        size: wgpu::Extent3d {
            width: 256,
            height: 256,
            depth_or_array_layers: slices,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: Some(wgpu::TextureViewDimension::D2Array),
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor {
        dimension: Some(wgpu::TextureViewDimension::D2Array),
        ..Default::default()
    });
    (texture, view)
}

fn create_mask_tile_array(
    device: &wgpu::Device,
    edge: u32,
    slices: u32,
) -> (wgpu::Texture, wgpu::TextureView) {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("photrez_mask_tile_pool"),
        size: wgpu::Extent3d {
            width: edge,
            height: edge,
            depth_or_array_layers: slices,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::R8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: Some(wgpu::TextureViewDimension::D2Array),
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor {
        dimension: Some(wgpu::TextureViewDimension::D2Array),
        ..Default::default()
    });
    (texture, view)
}

fn create_dummy_r8_texture(device: &wgpu::Device) -> (wgpu::Texture, wgpu::TextureView) {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("photrez_dummy_clip_alpha"),
        size: wgpu::Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::R8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
        texture_binding_view_dimension: Some(wgpu::TextureViewDimension::D2),
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor {
        dimension: Some(wgpu::TextureViewDimension::D2),
        ..Default::default()
    });
    (texture, view)
}

fn create_indirection(
    device: &wgpu::Device,
    max_layers: u32,
) -> (wgpu::Texture, wgpu::TextureView) {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("photrez_indirection"),
        size: wgpu::Extent3d {
            width: MAX_TILES,
            height: MAX_TILES,
            depth_or_array_layers: max_layers,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::R16Uint,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: Some(wgpu::TextureViewDimension::D2Array),
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor {
        dimension: Some(wgpu::TextureViewDimension::D2Array),
        ..Default::default()
    });
    (texture, view)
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
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    width: u32,
    height: u32,
) -> Option<Vec<u8>> {
    let row_bytes = width.checked_mul(4)?;
    let stride = row_bytes.next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
    let byte_len = u64::from(stride).checked_mul(u64::from(height))?;
    let staging = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("photrez_readback"),
        size: byte_len,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("photrez_readback_encoder"),
    });
    encoder.copy_texture_to_buffer(
        texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &staging,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(stride),
                rows_per_image: Some(height),
            },
        },
        wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
    );
    let submission = queue.submit([encoder.finish()]);
    let (tx, rx) = std::sync::mpsc::channel();
    staging
        .slice(..)
        .map_async(wgpu::MapMode::Read, move |result| {
            let _ = tx.send(result);
        });
    device
        .poll(wgpu::PollType::Wait {
            submission_index: submission,
            timeout: Some(READBACK_TIMEOUT),
        })
        .ok()?;
    rx.recv().ok()?.ok()?;
    let mapped = staging.slice(..).get_mapped_range().ok()?;
    let mut out = Vec::with_capacity((row_bytes as usize) * (height as usize));
    for row in mapped.chunks_exact(stride as usize).take(height as usize) {
        out.extend_from_slice(&row[..row_bytes as usize]);
    }
    drop(mapped);
    staging.unmap();
    Some(out)
}

#[cfg(feature = "test-support")]
pub fn create_test_device() -> Option<(Arc<wgpu::Device>, Arc<wgpu::Queue>)> {
    for (backends, limits) in [
        (wgpu::Backends::VULKAN, wgpu::Limits::downlevel_defaults()),
        (
            wgpu::Backends::GL,
            wgpu::Limits::downlevel_webgl2_defaults(),
        ),
    ] {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends,
            flags: wgpu::InstanceFlags::default(),
            backend_options: wgpu::BackendOptions::default(),
            memory_budget_thresholds: wgpu::MemoryBudgetThresholds::default(),
            display: None,
        });
        let Ok(adapter) = block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::LowPower,
            compatible_surface: None,
            force_fallback_adapter: false,
            apply_limit_buckets: false,
        })) else {
            continue;
        };
        let required_limits = limits
            .using_resolution(adapter.limits())
            .using_alignment(adapter.limits());
        if let Ok((device, queue)) = block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("photrez_test_device"),
            required_features: wgpu::Features::empty(),
            required_limits,
            memory_hints: wgpu::MemoryHints::MemoryUsage,
            trace: wgpu::Trace::Off,
            experimental_features: wgpu::ExperimentalFeatures::disabled(),
            default_queue: wgpu::QueueDescriptor::default(),
        })) {
            return Some((Arc::new(device), Arc::new(queue)));
        }
    }
    None
}

#[cfg(feature = "test-support")]
impl GpuBackend {
    /// Test-only: the presented texture as row-major RGBA8.
    pub fn read_presented_rgba(&self, presented: &PresentedTexture) -> Option<Vec<u8>> {
        read_texture(
            &self.device,
            &self.queue,
            &presented.texture,
            presented.width,
            presented.height,
        )
    }
}

#[cfg(test)]
mod tests;
