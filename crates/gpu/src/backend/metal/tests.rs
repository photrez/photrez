use super::*;
use crate::adjustment::BasicAdjustment;
use crate::blend::BlendMode;
use crate::frame::tests::TestFrame;
use crate::frame::{CropPreview, LayerDesc, LayerTransform, Viewport};
use crate::reference;
use crate::self_test::pixel_within_parity;

fn open_metal_device() -> Option<(Device, CommandQueue)> {
    let device = MTLCreateSystemDefaultDevice()?;
    let queue = device.newCommandQueue()?;
    Some((device, queue))
}

fn metal_backend() -> Option<(String, GpuBackend)> {
    let Some((device, queue)) = open_metal_device() else {
        eprintln!(
            "photrez-gpu macos-metal: MTLCreateSystemDefaultDevice() returned None (no Metal device on host)"
        );
        if crate::PLATFORM_HAS_GPU_BACKEND && std::env::var("CI").is_ok() {
            panic!(
                "CI requires a live Metal device when PLATFORM_HAS_GPU_BACKEND is enabled on macOS (no silent skip)"
            );
        }
        return None;
    };
    let name = device.name().to_string();
    let registry_id = device.registryID();
    let mut backend = GpuBackend::new(device, queue, 1)
        .unwrap_or_else(|error| panic!("GpuBackend::new failed on Metal ({name}): {error}"));
    backend.set_upload_budget(Duration::MAX);
    backend.set_cold_upload_cap(Duration::from_secs(30));
    eprintln!(
        "photrez-gpu macos-metal: device={name} registry_id={registry_id} cap={} max_dim={} max_layers={}",
        backend.capacity(),
        backend.max_texture_dim(),
        backend.max_layers(),
    );
    Some((name, backend))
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

fn remap_source_pixels(pixels: &mut [u8]) {
    for px in pixels.as_chunks_mut::<4>().0 {
        px[0] = 255u8.wrapping_sub(px[0]);
        px[1] = px[2].wrapping_add(97);
        px[2] = px[0].wrapping_add(43);
    }
}

fn two_layer_frame(blend: BlendMode) -> TestFrame {
    let mut frame = TestFrame::new(viewport());
    frame.push(layer(300, 260, BlendMode::Normal, 255), 2, 2);
    let top = frame.push(layer(300, 260, blend, 200), 2, 2);
    for tile in top.tiles.iter_mut().flatten() {
        remap_source_pixels(&mut tile.pixels);
        for (_, _, mip_pixels) in &mut tile.mips {
            remap_source_pixels(mip_pixels);
        }
    }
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
        &backend.command_queue,
        presented.texture(),
        presented.width(),
        presented.height(),
    )
    .expect("readback");
    (bytes, backend.stats())
}

#[test]
fn msl_shader_compiles_with_metal_toolchain_or_runtime() {
    let temp = std::env::temp_dir().join(format!("photrez-msl-compile-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&temp);
    std::fs::create_dir_all(&temp).expect("create temp dir");
    let src_path = temp.join("composite.metal");
    let air_path = temp.join("composite.air");
    std::fs::write(&src_path, composite_msl()).expect("write MSL source");

    let output = std::process::Command::new("xcrun")
        .args(["-sdk", "macosx", "metal", "-c"])
        .arg(&src_path)
        .arg("-o")
        .arg(&air_path)
        .output();
    let _ = std::fs::remove_dir_all(&temp);

    match output {
        Ok(result) if result.status.success() => {
            eprintln!("photrez-gpu macos-metal: offline xcrun metal compilation succeeded");
            return;
        }
        Ok(result) => {
            let stderr = String::from_utf8_lossy(&result.stderr);
            let missing_tool = stderr.contains("unable to find utility \"metal\"");
            if !missing_tool {
                panic!("xcrun -sdk macosx metal failed:\n{stderr}");
            }
        }
        Err(_) => {}
    }

    let Some(device) = MTLCreateSystemDefaultDevice() else {
        panic!("neither xcrun metal nor MTLCreateSystemDefaultDevice() could compile MSL");
    };
    let source = NSString::from_str(&composite_msl());
    let options = MTLCompileOptions::new();
    device
        .newLibraryWithSource_options_error(&source, Some(&options))
        .expect("runtime Metal library compile");
}

#[test]
fn metal_differential_suite_matches_cpu_reference() {
    let Some((device_name, mut backend)) = metal_backend() else {
        return;
    };

    {
        let canary = CanaryFixture::new();
        let vp = canary_viewport();
        let presented = backend.compose(&canary, vp, None).expect("canary compose");
        let gpu = read_texture(
            &backend.device,
            &backend.command_queue,
            presented.texture(),
            presented.width(),
            presented.height(),
        )
        .expect("canary readback");
        let cpu = reference::render(&canary, vp);
        assert_parity(&format!("{device_name}:y-orientation"), &gpu, &cpu);
    }

    for mode in BlendMode::ALL {
        let frame = two_layer_frame(mode);
        let (gpu, _) = compose_and_read(&mut backend, &frame, None);
        let cpu = reference::render(&frame, frame.viewport);
        assert_parity(&format!("{device_name}:{mode:?}"), &gpu, &cpu);
    }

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
        assert_parity(&format!("{device_name}:adjustment"), &gpu, &cpu);
    }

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
        assert_parity(&format!("{device_name}:transform"), &gpu, &cpu);
    }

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
            assert_parity(&format!("{device_name}:crop-preview"), &gpu, &cpu);
        }
        backend.set_crop_preview(CropPreview::default());
    }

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
            &format!("{device_name}:below-cache-invalidated"),
            &third,
            &cpu,
        );
    }
}

#[test]
fn failure_injection_and_limit_refusals_return_typed_errors() {
    let Some((_name, mut backend)) = metal_backend() else {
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

    let Some((_name, mut fail_backend)) = metal_backend() else {
        return;
    };
    fail_backend.set_simulated_fail_after(Some(1));
    assert!(fail_backend.compose(&frame, frame.viewport, None).is_ok());
    assert!(matches!(
        fail_backend.compose(&frame, frame.viewport, None),
        Err(GpuError::SimulatedFailure)
    ));
}
