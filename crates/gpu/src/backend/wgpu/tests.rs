//! Layer 1 Linux differential tests: real pixel execution on both Vulkan
//! (Mesa Lavapipe) and OpenGL/GLES 3.0 (Mesa llvmpipe with downlevel WebGL2 limits).

use super::*;
use crate::adjustment::BasicAdjustment;
use crate::blend::BlendMode;
use crate::frame::tests::TestFrame;
use crate::frame::{CropPreview, LayerDesc, LayerTransform, Viewport};
use crate::reference;
use crate::self_test::pixel_within_parity;

#[derive(Clone, Copy, Debug)]
enum TestBackendKind {
    Vulkan,
    GlesDownlevel,
}

impl TestBackendKind {
    fn label(self) -> &'static str {
        match self {
            Self::Vulkan => "vulkan",
            Self::GlesDownlevel => "gles-downlevel",
        }
    }

    fn wgpu_backends(self) -> wgpu::Backends {
        match self {
            Self::Vulkan => wgpu::Backends::VULKAN,
            Self::GlesDownlevel => wgpu::Backends::GL,
        }
    }

    fn base_limits(self) -> wgpu::Limits {
        match self {
            Self::Vulkan => wgpu::Limits::downlevel_defaults(),
            Self::GlesDownlevel => wgpu::Limits::downlevel_webgl2_defaults(),
        }
    }
}

fn create_device_for(
    kind: TestBackendKind,
) -> Option<(wgpu::AdapterInfo, Arc<wgpu::Device>, Arc<wgpu::Queue>)> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: kind.wgpu_backends(),
        flags: wgpu::InstanceFlags::default(),
        backend_options: wgpu::BackendOptions::default(),
        memory_budget_thresholds: wgpu::MemoryBudgetThresholds::default(),
        display: None,
    });
    let adapters = block_on(instance.enumerate_adapters(kind.wgpu_backends()));
    let adapter = adapters.into_iter().next().or_else(|| {
        block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::LowPower,
            compatible_surface: None,
            force_fallback_adapter: false,
            apply_limit_buckets: false,
        }))
        .ok()
    });
    let Some(adapter) = adapter else {
        if std::env::var("CI").is_ok() {
            panic!(
                "CI requires a real {} adapter (no silent skip)",
                kind.label()
            );
        }
        return None;
    };
    let info = adapter.get_info();
    let required_limits = match kind {
        TestBackendKind::Vulkan => kind
            .base_limits()
            .using_resolution(adapter.limits())
            .using_alignment(adapter.limits()),
        // Keep exact GLES 3.0 downlevel limits (0 storage buffers, 256 array layers, 2048 dim).
        TestBackendKind::GlesDownlevel => kind.base_limits(),
    };
    let (device, queue) = block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some(kind.label()),
        required_features: wgpu::Features::empty(),
        required_limits,
        memory_hints: wgpu::MemoryHints::MemoryUsage,
        trace: wgpu::Trace::Off,
        experimental_features: wgpu::ExperimentalFeatures::disabled(),
        default_queue: wgpu::QueueDescriptor::default(),
    }))
    .unwrap_or_else(|error| {
        panic!(
            "failed to open {} device ({:?}): {error}",
            kind.label(),
            info
        )
    });
    Some((info, Arc::new(device), Arc::new(queue)))
}

fn backend_for(kind: TestBackendKind) -> Option<(wgpu::AdapterInfo, GpuBackend)> {
    let (info, device, queue) = create_device_for(kind)?;
    let mut backend = GpuBackend::new(device, queue, 1).unwrap_or_else(|error| {
        panic!(
            "GpuBackend::new failed on {} ({}): {error}",
            kind.label(),
            info.name
        )
    });
    backend.set_upload_budget(Duration::MAX);
    backend.set_cold_upload_cap(Duration::from_secs(30));
    Some((info, backend))
}

fn viewport() -> Viewport {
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

fn layer(width: u32, height: u32, blend: BlendMode, opacity: u8) -> LayerDesc {
    LayerDesc {
        uid: (u64::from(width) << 32) | (u64::from(height) + u64::from(opacity)),
        width,
        height,
        opacity,
        blend,
        adjustment: BasicAdjustment::NONE,
        transform: LayerTransform::IDENTITY,
    }
}

fn two_layer_frame(blend: BlendMode) -> TestFrame {
    let mut frame = TestFrame::new(viewport());
    frame.push(layer(300, 260, BlendMode::Normal, 255), 2, 2);
    frame.push(layer(300, 260, blend, 200), 2, 2);
    frame
}

fn assert_parity(name: &str, gpu: &[u8], cpu: &[u8]) {
    assert_eq!(gpu.len(), cpu.len(), "{name}: length mismatch");
    for (index, (g, c)) in gpu
        .as_chunks::<4>()
        .0
        .iter()
        .zip(cpu.as_chunks::<4>().0)
        .enumerate()
    {
        assert!(
            pixel_within_parity(*g, *c),
            "{name}: pixel {index} mismatch gpu={g:?} cpu={c:?}"
        );
    }
}

fn compose_and_read(
    backend: &mut GpuBackend,
    frame: &TestFrame,
    active: Option<usize>,
) -> (Vec<u8>, FrameStats) {
    let presented = backend
        .compose(frame, frame.viewport, active)
        .expect("compose");
    let bytes = read_texture(
        &backend.device,
        &backend.queue,
        presented.texture(),
        presented.width(),
        presented.height(),
    )
    .expect("readback");
    (bytes, backend.stats())
}

fn run_full_differential_suite(kind: TestBackendKind) {
    let Some((info, mut backend)) = backend_for(kind) else {
        return;
    };
    eprintln!(
        "photrez-gpu {}: adapter={} backend={:?} type={:?} cap={} max_dim={} max_layers={}",
        kind.label(),
        info.name,
        info.backend,
        info.device_type,
        backend.capacity(),
        backend.max_texture_dim(),
        backend.max_layers(),
    );

    match kind {
        TestBackendKind::Vulkan => assert_eq!(info.backend, wgpu::Backend::Vulkan),
        TestBackendKind::GlesDownlevel => {
            assert_eq!(info.backend, wgpu::Backend::Gl);
            assert_eq!(backend.capacity(), 256);
            assert_eq!(backend.max_texture_dim(), 2048);
            assert_eq!(backend.max_layers(), 256);
        }
    }

    // 1. Asymmetric Y-orientation corner markers (catches any vertical/horizontal flip).
    {
        let canary = CanaryFixture::new();
        let vp = canary_viewport();
        let presented = backend.compose(&canary, vp, None).expect("canary compose");
        let gpu = read_texture(
            &backend.device,
            &backend.queue,
            presented.texture(),
            presented.width(),
            presented.height(),
        )
        .expect("canary readback");
        let cpu = reference::render(&canary, vp);
        assert_parity(&format!("{}:y-orientation", kind.label()), &gpu, &cpu);
    }

    // 2. All 12 blend modes + clipped edge tiles (300x260 is not a multiple of 256).
    for mode in BlendMode::ALL {
        let frame = two_layer_frame(mode);
        let (gpu, _) = compose_and_read(&mut backend, &frame, None);
        let cpu = reference::render(&frame, frame.viewport);
        assert_parity(&format!("{}:{mode:?}", kind.label()), &gpu, &cpu);
    }

    // 3. Non-zero Brightness / Contrast / Saturation adjustment.
    {
        let mut frame = TestFrame::new(viewport());
        frame.push(layer(300, 260, BlendMode::Normal, 255), 2, 2);
        frame.layers[0].desc.adjustment = BasicAdjustment {
            brightness: -50.0,
            contrast: 100.0,
            saturation: 50.0,
        };
        let (gpu, _) = compose_and_read(&mut backend, &frame, None);
        let cpu = reference::render(&frame, frame.viewport);
        assert_parity(&format!("{}:adjustment", kind.label()), &gpu, &cpu);
    }

    // 4. Scale, rotation, and flip transform.
    {
        let mut frame = TestFrame::new(viewport());
        frame.push(layer(300, 260, BlendMode::Normal, 255), 2, 2);
        frame.layers[0].desc.transform = LayerTransform {
            x: 20.0,
            y: -10.0,
            scale_x: 1.3,
            scale_y: 0.7,
            rotation_degrees: 30.0,
            flip_h: true,
            flip_v: false,
        };
        let (gpu, _) = compose_and_read(&mut backend, &frame, None);
        let cpu = reference::render(&frame, frame.viewport);
        assert_parity(&format!("{}:transform", kind.label()), &gpu, &cpu);
    }

    // 5. CropPreview pan + rotated pivot.
    {
        let frame = two_layer_frame(BlendMode::Normal);
        let (sin, cos) = 15.0_f32.to_radians().sin_cos();
        for crop in [
            CropPreview {
                offset_x: 11.5,
                offset_y: -7.25,
                ..CropPreview::default()
            },
            CropPreview {
                offset_x: -4.0,
                offset_y: 9.0,
                cos,
                sin,
                pivot_x: 140.0,
                pivot_y: 120.0,
                has_pivot: true,
            },
        ] {
            backend.set_crop_preview(crop);
            let (gpu, _) = compose_and_read(&mut backend, &frame, None);
            let cpu = reference::render_with_crop(&frame, frame.viewport, crop);
            assert_parity(&format!("{}:crop-preview", kind.label()), &gpu, &cpu);
        }
        backend.set_crop_preview(CropPreview::default());
    }

    // 6. BelowCache hit and invalidation.
    {
        let mut frame = two_layer_frame(BlendMode::Multiply);
        let (first, stats1) = compose_and_read(&mut backend, &frame, Some(1));
        assert!(stats1.below_cache_stored);
        assert!(!stats1.below_cache_hit);
        let (second, stats2) = compose_and_read(&mut backend, &frame, Some(1));
        assert!(stats2.below_cache_hit);
        assert_eq!(stats2.passes, 1);
        assert_eq!(first, second);
        frame.layers[0].desc.opacity = 180;
        let (third, stats3) = compose_and_read(&mut backend, &frame, Some(1));
        assert!(!stats3.below_cache_hit);
        let cpu = reference::render(&frame, frame.viewport);
        assert_parity(
            &format!("{}:below-cache-invalidated", kind.label()),
            &third,
            &cpu,
        );
    }

    // 7. Blit into host-owned RENDER_ATTACHMENT | TEXTURE_BINDING target (Rgba8Unorm & Bgra8Unorm).
    {
        let canary = CanaryFixture::new();
        let vp = canary_viewport();
        let cpu = reference::render(&canary, vp);
        for format in [
            wgpu::TextureFormat::Rgba8Unorm,
            wgpu::TextureFormat::Bgra8Unorm,
        ] {
            let target = backend.device.create_texture(&wgpu::TextureDescriptor {
                label: Some("test_dynamic_target"),
                size: wgpu::Extent3d {
                    width: vp.texture_width,
                    height: vp.texture_height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
                texture_binding_view_dimension: Some(wgpu::TextureViewDimension::D2),
            });
            let view = target.create_view(&wgpu::TextureViewDescriptor::default());
            backend
                .compose_into(&canary, vp, None, &view, format)
                .expect("compose_into");
            let mut gpu = read_texture(
                &backend.device,
                &backend.queue,
                &target,
                vp.texture_width,
                vp.texture_height,
            )
            .expect("blit readback");
            if format == wgpu::TextureFormat::Bgra8Unorm {
                for px in gpu.as_chunks_mut::<4>().0 {
                    px.swap(0, 2);
                }
            }
            assert_parity(&format!("{}:blit-{format:?}", kind.label()), &gpu, &cpu);
        }
    }
}

#[test]
fn vulkan_lavapipe_differential_suite_matches_cpu_reference() {
    run_full_differential_suite(TestBackendKind::Vulkan);
}

#[test]
fn gles_llvmpipe_downlevel_differential_suite_matches_cpu_reference() {
    run_full_differential_suite(TestBackendKind::GlesDownlevel);
}

#[test]
fn failure_injection_and_limit_refusals_return_typed_errors() {
    let Some((_info, mut backend)) = backend_for(TestBackendKind::Vulkan) else {
        return;
    };
    let frame = two_layer_frame(BlendMode::Normal);
    let oversized = Viewport {
        texture_width: backend.max_texture_dim() + 1,
        texture_height: 16,
        ..frame.viewport
    };
    assert!(matches!(
        backend.compose(&frame, oversized, None),
        Err(GpuError::TextureTooLarge { .. })
    ));

    let mut too_many = TestFrame::new(viewport());
    let limit = backend.max_layers() as usize + 1;
    for index in 0..limit {
        let mut desc = layer(16, 16, BlendMode::Normal, 255);
        desc.uid = index as u64 + 1;
        too_many.push(desc, 1, 1);
    }
    assert!(matches!(
        backend.compose(&too_many, too_many.viewport, None),
        Err(GpuError::TooManyLayers { .. })
    ));

    // Use a fresh backend so prior refusal calls do not advance the frame counter.
    let Some((_info, mut fail_backend)) = backend_for(TestBackendKind::Vulkan) else {
        return;
    };
    fail_backend.set_simulated_fail_after(Some(1));
    assert!(fail_backend.compose(&frame, frame.viewport, None).is_ok());
    assert!(matches!(
        fail_backend.compose(&frame, frame.viewport, None),
        Err(GpuError::SimulatedFailure)
    ));
}
