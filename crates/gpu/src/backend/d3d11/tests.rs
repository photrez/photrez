//! Differential tests: the assembled shaders on a real D3D11 device against
//! the CPU reference in `crate::reference`.

use super::*;
use crate::adjustment::BasicAdjustment;
use crate::blend::BlendMode;
use crate::frame::tests::TestFrame;
use crate::frame::{CropPreview, LayerDesc, LayerTransform, Viewport};
use crate::reference;
use crate::shader_asm::{Kernel, ShaderProfile};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP, D3D_FEATURE_LEVEL_10_1, D3D_FEATURE_LEVEL_11_0,
    D3D_FEATURE_LEVEL_11_1,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION, D3D11CreateDevice,
};

/// A real device, or a loud failure: tests that silently return would let
/// Windows CI pass without rendering one pixel. WARP is part of the D3D11
/// runtime, so a host with neither driver is broken, not merely headless.
fn test_device() -> (ID3D11Device, ID3D11DeviceContext) {
    let levels = [
        D3D_FEATURE_LEVEL_11_1,
        D3D_FEATURE_LEVEL_11_0,
        D3D_FEATURE_LEVEL_10_1,
    ];
    let mut last_error = None;
    for driver in [D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP] {
        let mut device = None;
        let mut context = None;
        let mut level = D3D_FEATURE_LEVEL(0);
        let result = unsafe {
            D3D11CreateDevice(
                None,
                driver,
                windows::Win32::Foundation::HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                Some(&levels),
                D3D11_SDK_VERSION,
                Some(&mut device),
                Some(&mut level),
                Some(&mut context),
            )
        };
        match result {
            Ok(()) => return (device.expect("device"), context.expect("context")),
            Err(error) => last_error = Some(error),
        }
    }
    panic!("no D3D11 device from hardware or WARP: {last_error:?}");
}

fn scratch_cache(name: &str) -> ShaderCache {
    let root = std::env::temp_dir().join(format!(
        "photrez-gpu-shader-cache-{}-{name}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    ShaderCache::new(root)
}

fn backend(name: &str) -> Option<(ID3D11Device, GpuBackend)> {
    let (device, _context) = test_device();
    let mut backend = GpuBackend::with_cache(&device, 1, scratch_cache(name)).expect("gpu backend");
    backend.set_upload_budget(Duration::MAX);
    backend.set_cold_upload_cap(Duration::from_secs(30));
    Some((device, backend))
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
        visible: true,
        mask: None,
        clipping_mask: false,
    }
}

fn two_layer_frame(blend: BlendMode) -> TestFrame {
    let mut frame = TestFrame::new(viewport());
    frame.push(layer(300, 260, BlendMode::Normal, 255), 2, 2);
    frame.push(layer(300, 260, blend, 200), 2, 2);
    frame
}

fn parity(gpu: &[u8], cpu: &[u8]) -> (f64, u8) {
    let mut max_weighted = 0.0f64;
    let mut max_alpha = 0u8;
    for (g, c) in gpu.as_chunks::<4>().0.iter().zip(cpu.as_chunks::<4>().0) {
        for channel in 0..3 {
            let g = f64::from(g[channel]) * f64::from(g[3]) / 255.0;
            let c = f64::from(c[channel]) * f64::from(c[3]) / 255.0;
            max_weighted = max_weighted.max((g - c).abs());
        }
        max_alpha = max_alpha.max(g[3].abs_diff(c[3]));
    }
    (max_weighted, max_alpha)
}

/// Whether one pixel stays inside the 1/255 contract. An alpha step of at
/// most one is allowed, and it can shift the alpha-weighted colour by its own
/// fraction of the largest channel; with no alpha step the bound stays 1.0.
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

fn pixels_within_parity(gpu: &[u8], cpu: &[u8]) -> bool {
    gpu.as_chunks::<4>()
        .0
        .iter()
        .zip(cpu.as_chunks::<4>().0)
        .all(|(g, c)| pixel_within_parity(*g, *c))
}

#[test]
fn one_step_rounding_survives_a_one_step_alpha_delta() {
    // WARP's transform pixel: weighted 287/255 with a one-step alpha delta.
    assert!(pixels_within_parity(
        &[44, 92, 134, 152],
        &[43, 92, 135, 153]
    ));
    assert!(pixels_within_parity(&[0, 0, 0, 255], &[1, 0, 0, 255]));
    assert!(!pixels_within_parity(&[0, 0, 0, 255], &[2, 0, 0, 255]));
    assert!(!pixels_within_parity(&[0, 0, 0, 100], &[0, 0, 0, 102]));
}

#[test]
fn a_two_step_error_on_an_opaque_pixel_fails_beside_an_alpha_step() {
    // One pixel moves alpha by one; another, opaque, is off by two. The
    // alpha-step pixel must not loosen the opaque pixel's bound.
    let gpu = [0, 0, 0, 255, 10, 10, 10, 100];
    let cpu = [2, 0, 0, 255, 10, 10, 10, 101];
    assert!(!pixels_within_parity(&gpu, &cpu));
}

fn assert_parity(name: &str, gpu: &[u8], cpu: &[u8]) {
    let (weighted, alpha) = parity(gpu, cpu);
    if !pixels_within_parity(gpu, cpu) {
        let first = gpu
            .as_chunks::<4>()
            .0
            .iter()
            .zip(cpu.as_chunks::<4>().0)
            .enumerate()
            .find(|(_, (g, c))| g != c)
            .map(|(index, (g, c))| (index, *g, *c));
        panic!("{name}: weighted delta {weighted}, alpha delta {alpha}, first {first:?}");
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
        &backend.context,
        presented.texture(),
        presented.width(),
        presented.height(),
    )
    .expect("readback");
    (bytes, backend.stats())
}

#[test]
fn all_twelve_blend_modes_match_the_reference() {
    let Some((_device, mut backend)) = backend("blends") else {
        return;
    };
    for mode in BlendMode::ALL {
        let frame = two_layer_frame(mode);
        let (gpu, _) = compose_and_read(&mut backend, &frame, None);
        let cpu = reference::render(&frame, frame.viewport);
        assert_parity(&format!("{mode:?}"), &gpu, &cpu);
    }
}

#[test]
fn a_crop_pan_shifts_the_visible_tile_range() {
    let viewport = viewport();
    let layer = layer(300, 260, BlendMode::Normal, 255);
    let base = visible_tiles(&viewport, &layer, 0, CropPreview::default()).expect("visible");
    assert_eq!(base, (0, 0, 2, 2));
    let panned = visible_tiles(
        &viewport,
        &layer,
        0,
        CropPreview {
            offset_x: 150.0,
            ..CropPreview::default()
        },
    )
    .expect("still visible");
    assert_eq!(panned, (0, 0, 1, 2), "the panned page shows fewer columns");
}

#[test]
fn the_crop_preview_inverse_matches_the_reference() {
    let Some((_device, mut backend)) = backend("crop-preview") else {
        return;
    };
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
        assert_parity("crop-preview", &gpu, &cpu);
    }
}

#[test]
fn basic_adjustment_matches_the_reference() {
    let Some((_device, mut backend)) = backend("adjust") else {
        return;
    };
    let mut frame = TestFrame::new(viewport());
    frame.push(layer(300, 260, BlendMode::Normal, 255), 2, 2);
    let desc = &mut frame.layers[0].desc;
    desc.adjustment = BasicAdjustment {
        brightness: -50.0,
        contrast: 100.0,
        saturation: 50.0,
    };
    let (gpu, _) = compose_and_read(&mut backend, &frame, None);
    let cpu = reference::render(&frame, frame.viewport);
    assert_parity("adjustment", &gpu, &cpu);
}

#[test]
fn clipped_edge_tiles_match_the_reference() {
    let Some((_device, mut backend)) = backend("edges") else {
        return;
    };
    // 300x260 is not a tile multiple: the right and bottom tiles are clipped.
    let mut frame = TestFrame::new(viewport());
    frame.push(layer(300, 260, BlendMode::Normal, 255), 2, 2);
    frame.push(layer(300, 260, BlendMode::Multiply, 180), 2, 2);
    let (gpu, _) = compose_and_read(&mut backend, &frame, None);
    let cpu = reference::render(&frame, frame.viewport);
    assert_parity("edges", &gpu, &cpu);
}

#[test]
fn rotated_and_scaled_layer_matches_the_reference() {
    let Some((_device, mut backend)) = backend("transform") else {
        return;
    };
    let mut frame = TestFrame::new(viewport());
    frame.push(layer(300, 260, BlendMode::Normal, 255), 2, 2);
    let desc = &mut frame.layers[0].desc;
    desc.transform = LayerTransform {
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
    assert_parity("transform", &gpu, &cpu);
}

#[test]
fn a_mixed_layer_stack_matches_the_reference() {
    let Some((_device, mut backend)) = backend("mixed") else {
        return;
    };
    // A frame shaped like a mixed raster, shape and text stack: three bitmap
    // sizes, a transform, an adjustment and a blend mode each.
    let mut frame = TestFrame::new(viewport());
    frame.push(layer(300, 260, BlendMode::Normal, 255), 2, 2);
    frame.push(layer(64, 48, BlendMode::Multiply, 200), 1, 1);
    frame.push(layer(180, 96, BlendMode::Screen, 160), 1, 1);
    frame.layers[1].desc.transform = LayerTransform {
        x: 30.0,
        y: 40.0,
        ..LayerTransform::IDENTITY
    };
    frame.layers[2].desc.adjustment = BasicAdjustment {
        brightness: 12.0,
        contrast: -8.0,
        saturation: 20.0,
    };
    let (gpu, _) = compose_and_read(&mut backend, &frame, Some(1));
    let cpu = reference::render(&frame, frame.viewport);
    assert_parity("mixed", &gpu, &cpu);
}

#[test]
fn lod_one_sampling_matches_the_reference() {
    let Some((_device, mut backend)) = backend("lod") else {
        return;
    };
    let mut viewport = viewport();
    viewport.page_width = 150.0;
    viewport.page_height = 130.0;
    let mut frame = TestFrame::new(viewport);
    frame.push(layer(300, 260, BlendMode::Normal, 255), 2, 2);
    assert_eq!(crate::lod::select_lod(viewport.scale()), 1);
    let (gpu, _) = compose_and_read(&mut backend, &frame, None);
    let cpu = reference::render(&frame, frame.viewport);
    assert_parity("lod1", &gpu, &cpu);
}

#[test]
fn both_pixel_profiles_compile_to_dxbc() {
    let cache = scratch_cache("profiles");
    for kernel in [Kernel::CompositeTile, Kernel::CompositeClipBase] {
        for profile in ShaderProfile::ALL {
            let bytecode = compile_shader(kernel, profile.target(), &cache).expect("compile");
            assert_eq!(&bytecode[..4], b"DXBC", "{kernel:?} {}", profile.target());
            let again = compile_shader(kernel, profile.target(), &cache).expect("cached");
            assert_eq!(bytecode, again);
        }
    }
}

#[test]
fn layer_masks_and_clipping_masks_match_the_reference() {
    let Some((_device, mut backend)) = backend("masks-and-clipping") else {
        return;
    };

    for (label, default_value, inverted, enabled) in [
        ("uniform-reveal", 255u8, false, true),
        ("uniform-hide", 0u8, false, true),
        ("uniform-hide-inverted", 0u8, true, true),
        ("uniform-mid", 128u8, false, true),
        ("disabled-hide", 0u8, false, false),
    ] {
        let frame = crate::frame::tests::uniform_mask_frame(default_value, inverted, enabled);
        let (gpu, stats) = compose_and_read(&mut backend, &frame, None);
        assert_eq!(stats.mask_tile_uploads, 0, "{label}: 0 mask uploads");
        assert_eq!(stats.mask_tiles_resident, 0, "{label}: 0 mask slices");
        let cpu = reference::render(&frame, frame.viewport);
        assert_parity(label, &gpu, &cpu);
    }

    let unlinked_mask_transform = LayerTransform {
        x: 24.5,
        y: -14.25,
        scale_x: 0.9,
        scale_y: 1.15,
        rotation_degrees: 22.0,
        flip_h: true,
        flip_v: false,
    };
    let moved_layer_transform = LayerTransform {
        x: -12.0,
        y: 18.0,
        scale_x: 1.1,
        scale_y: 0.85,
        rotation_degrees: -15.0,
        flip_h: false,
        flip_v: true,
    };
    for (idx, (label, default_value, inverted, mask_tx, layer_tx)) in [
        (
            "painted-default0",
            0u8,
            false,
            LayerTransform::IDENTITY,
            LayerTransform::IDENTITY,
        ),
        (
            "painted-default255-inverted",
            255u8,
            true,
            LayerTransform::IDENTITY,
            LayerTransform::IDENTITY,
        ),
        (
            "painted-unlinked-transform",
            0u8,
            false,
            unlinked_mask_transform,
            moved_layer_transform,
        ),
        (
            "painted-linked-transform",
            255u8,
            false,
            moved_layer_transform,
            moved_layer_transform,
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let frame = crate::frame::tests::multi_tile_painted_mask_frame(
            default_value,
            inverted,
            mask_tx,
            layer_tx,
            10_000 + idx as u64 * 100,
        );
        let (gpu, stats) = compose_and_read(&mut backend, &frame, None);
        assert!(
            stats.mask_tiles_resident > 0,
            "{label}: mask tiles resident"
        );
        let cpu = reference::render(&frame, frame.viewport);
        assert_parity(label, &gpu, &cpu);
    }

    for (label, blend_a, blend_b) in [
        (
            "clip-multiply-screen",
            BlendMode::Multiply,
            BlendMode::Screen,
        ),
        (
            "clip-overlay-hardlight",
            BlendMode::Overlay,
            BlendMode::HardLight,
        ),
    ] {
        let frame = crate::frame::tests::clipping_run_frame(blend_a, blend_b);
        let (gpu, _) = compose_and_read(&mut backend, &frame, None);
        let cpu = reference::render(&frame, frame.viewport);
        assert_parity(label, &gpu, &cpu);
    }
    {
        let frame = crate::frame::tests::hidden_base_and_orphan_clipping_frame();
        let (gpu, _) = compose_and_read(&mut backend, &frame, None);
        let cpu = reference::render(&frame, frame.viewport);
        assert_parity("clip-hidden-orphan", &gpu, &cpu);
    }

    {
        let mut frame =
            crate::frame::tests::clipping_run_frame(BlendMode::Multiply, BlendMode::Screen);
        let cpu_initial = reference::render(&frame, frame.viewport);
        let (gpu_in1, stats_in1) = compose_and_read(&mut backend, &frame, Some(2));
        assert!(stats_in1.below_cache_stored);
        assert_parity("below-clip-inside-1", &gpu_in1, &cpu_initial);

        frame.layers[2].desc.opacity = 130;
        frame.layers[3].desc.adjustment.brightness = 30.0;
        let (gpu_in2, stats_in2) = compose_and_read(&mut backend, &frame, Some(2));
        assert!(stats_in2.below_cache_hit);
        let cpu_edited = reference::render(&frame, frame.viewport);
        assert_parity("below-clip-inside-edit", &gpu_in2, &cpu_edited);

        let (gpu_ab1, stats_ab1) = compose_and_read(&mut backend, &frame, Some(4));
        assert!(stats_ab1.below_cache_stored);
        assert_parity("below-clip-above-1", &gpu_ab1, &cpu_edited);

        frame.layers[4].desc.opacity = 90;
        let (gpu_ab2, stats_ab2) = compose_and_read(&mut backend, &frame, Some(4));
        assert!(stats_ab2.below_cache_hit);
        assert_eq!(stats_ab2.passes, 1);
        let cpu_top_edited = reference::render(&frame, frame.viewport);
        assert_parity("below-clip-above-hit", &gpu_ab2, &cpu_top_edited);

        if let Some(mask) = frame.layers[1].desc.mask.as_mut() {
            mask.inverted = true;
        }
        let (gpu_inv, stats_inv) = compose_and_read(&mut backend, &frame, Some(4));
        assert!(!stats_inv.below_cache_hit);
        let cpu_inv = reference::render(&frame, frame.viewport);
        assert_parity("below-clip-mask-invalidated", &gpu_inv, &cpu_inv);
    }
}

#[test]
fn a_failing_frame_reports_the_error_after_the_limit() {
    let Some((_device, mut backend)) = backend("fail-after") else {
        return;
    };
    let frame = two_layer_frame(BlendMode::Normal);
    backend.set_simulated_fail_after(Some(2));
    assert!(backend.compose(&frame, frame.viewport, None).is_ok());
    assert!(backend.compose(&frame, frame.viewport, None).is_ok());
    assert!(matches!(
        backend.compose(&frame, frame.viewport, None),
        Err(GpuError::SimulatedFailure)
    ));
}

#[test]
fn blank_layers_upload_nothing() {
    let Some((_device, mut backend)) = backend("blank") else {
        return;
    };
    let mut frame = TestFrame::new(viewport());
    frame.push(layer(300, 260, BlendMode::Normal, 255), 2, 2);
    frame.layers[0].tiles.fill(None);
    let (gpu, stats) = compose_and_read(&mut backend, &frame, None);
    assert_eq!(stats.tile_uploads, 0);
    assert!(gpu.iter().all(|byte| *byte == 0));
}

#[test]
fn resident_tiles_are_not_uploaded_twice() {
    let Some((_device, mut backend)) = backend("reuse") else {
        return;
    };
    let frame = two_layer_frame(BlendMode::Normal);
    let (_, first) = compose_and_read(&mut backend, &frame, None);
    assert!(first.tile_uploads > 0);
    let (_, second) = compose_and_read(&mut backend, &frame, None);
    assert_eq!(second.tile_uploads, 0);
}

#[test]
fn resident_tiles_render_when_the_upload_budget_is_spent() {
    let Some((_device, mut backend)) = backend("budget") else {
        return;
    };
    let frame = two_layer_frame(BlendMode::Normal);
    // The bottom layer as the active one keeps the below-layer cache out of
    // the measurement, so the second compose must redraw every layer.
    let (fully_uploaded, first) = compose_and_read(&mut backend, &frame, Some(0));
    assert!(first.tile_uploads > 0);
    backend.set_upload_budget(Duration::ZERO);
    let (budget_spent, second) = compose_and_read(&mut backend, &frame, Some(0));
    assert_eq!(second.tile_uploads, 0, "nothing new can be uploaded");
    assert!(
        budget_spent == fully_uploaded,
        "resident tiles still sample their slices"
    );
}

#[test]
fn a_cold_frame_with_a_spent_budget_uploads_instead_of_blanking() {
    let Some((_device, mut backend)) = backend("cold-budget") else {
        return;
    };
    let frame = two_layer_frame(BlendMode::Normal);
    backend.set_upload_budget(Duration::ZERO);
    // The bottom layer as the active one keeps the below-layer cache out.
    let (gpu, stats) = compose_and_read(&mut backend, &frame, Some(0));
    assert!(
        !stats.uploads_deferred,
        "cold tiles finish under the safety cap instead of deferring to 0xFFFF"
    );
    let cpu = reference::render(&frame, frame.viewport);
    assert_parity("cold-budget", &gpu, &cpu);
}

#[test]
fn a_cold_frame_defers_when_the_cold_upload_cap_is_spent() {
    let Some((_device, mut backend)) = backend("cold-cap-spent") else {
        return;
    };
    let frame = two_layer_frame(BlendMode::Normal);
    backend.set_upload_budget(Duration::ZERO);
    backend.set_cold_upload_cap(Duration::ZERO);
    let (_, stats) = compose_and_read(&mut backend, &frame, Some(0));
    assert!(
        stats.uploads_deferred,
        "an expired cold safety cap defers remaining cold uploads"
    );
}

#[test]
fn a_deferred_edit_keeps_the_last_resident_tile() {
    let Some((_device, mut backend)) = backend("deferred-fallback") else {
        return;
    };
    let mut frame = TestFrame::new(viewport());
    frame.push(layer(256, 256, BlendMode::Normal, 255), 1, 1);
    // Keep the below-layer cache out of the measurement: layer 0 is active.
    let (before, first) = compose_and_read(&mut backend, &frame, Some(0));
    assert!(first.tile_uploads > 0);
    let tile = frame.layers[0].tiles[0].as_mut().expect("tile");
    tile.block_id += 100;
    tile.pixels.fill(17);
    for pixel in tile.pixels.as_chunks_mut::<4>().0 {
        pixel[3] = 255;
    }
    backend.set_upload_budget(Duration::ZERO);
    let (deferred, stats) = compose_and_read(&mut backend, &frame, Some(0));
    assert!(stats.uploads_deferred, "the edit upload was deferred");
    assert_eq!(
        deferred, before,
        "a deferred edit still samples the last resident bytes instead of a blank slice"
    );
    backend.set_upload_budget(Duration::MAX);
    let (after, stats) = compose_and_read(&mut backend, &frame, Some(0));
    assert!(stats.tile_uploads > 0);
    assert_ne!(after, before, "the resumed upload shows the edited bytes");
}

#[test]
fn a_layer_dimension_change_drops_its_resident_fallbacks() {
    let Some((_device, mut backend)) = backend("fallback-dims") else {
        return;
    };
    let mut frame = TestFrame::new(viewport());
    frame.push(layer(256, 256, BlendMode::Normal, 255), 1, 1);
    // The only layer as the active one keeps the below-layer cache out.
    let (_, first) = compose_and_read(&mut backend, &frame, Some(0));
    assert!(first.tile_uploads > 0);
    let uid = frame.layers[0].desc.uid;
    assert!(
        backend
            .last_resident
            .keys()
            .any(|(layer, ..)| *layer == uid),
        "the first frame recorded fallbacks"
    );

    let mut resized = TestFrame::new(viewport());
    let mut desc = layer(128, 128, BlendMode::Normal, 255);
    desc.uid = uid;
    resized.push(desc, 1, 1);
    // A fresh block id keeps the pool from answering with the old tile.
    resized.layers[0].tiles[0].as_mut().expect("tile").block_id = 99;
    backend.set_upload_budget(Duration::ZERO);
    let (_, stats) = compose_and_read(&mut backend, &resized, Some(0));
    assert!(
        !stats.uploads_deferred,
        "a resized layer uploads cold instead of reusing slices from the old size"
    );
}

#[test]
fn a_per_document_refusal_leaves_the_backend_usable() {
    let Some((_device, mut backend)) = backend("refusal-reuse") else {
        return;
    };
    let mut too_many = TestFrame::new(viewport());
    for _ in 0..=MAX_LAYERS {
        too_many.push(layer(8, 8, BlendMode::Normal, 255), 1, 1);
    }
    assert!(matches!(
        backend.compose(&too_many, viewport(), None),
        Err(GpuError::TooManyLayers { .. })
    ));

    let mut valid = TestFrame::new(viewport());
    valid.push(layer(300, 260, BlendMode::Normal, 255), 2, 2);
    let (gpu, _) = compose_and_read(&mut backend, &valid, None);
    let cpu = reference::render(&valid, valid.viewport);
    assert_parity("after-refusal", &gpu, &cpu);
}

#[test]
fn a_crop_offset_can_reveal_a_page_outside_the_texture() {
    let viewport = Viewport {
        texture_width: 100,
        texture_height: 100,
        document_width: 100,
        document_height: 100,
        page_x: 200.0,
        page_y: 0.0,
        page_width: 100.0,
        page_height: 100.0,
    };
    let layer = layer(100, 100, BlendMode::Normal, 255);
    assert!(
        visible_tiles(&viewport, &layer, 0, CropPreview::default()).is_none(),
        "the page is outside the texture"
    );
    let crop = CropPreview {
        offset_x: -150.0,
        ..CropPreview::default()
    };
    assert!(
        visible_tiles(&viewport, &layer, 0, crop).is_some(),
        "the crop inverse brings the page back into the texture"
    );
}

#[test]
fn the_fallback_map_is_pruned_to_the_pool() {
    let Some((_device, mut backend)) = backend("fallback-prune") else {
        return;
    };
    backend.pool = TilePool::new(1);
    let live = TileKey {
        layer: 1,
        block: 7,
        lod: 0,
        tx: 0,
        ty: 0,
    };
    let _ = backend.pool.acquire(live);
    backend.last_resident.insert((1, 0, 0, 0), live);
    for address in 0..8u64 {
        backend.last_resident.insert(
            (address + 10, 0, 0, 0),
            TileKey {
                layer: address + 10,
                block: address,
                lod: 0,
                tx: 0,
                ty: 0,
            },
        );
    }
    backend.prune_last_resident();
    assert_eq!(
        backend.last_resident.len(),
        1,
        "only the still-resident address survives"
    );
    assert!(backend.last_resident.contains_key(&(1, 0, 0, 0)));
}

#[test]
fn a_document_switch_forgets_resident_fallbacks() {
    let Some((_device, mut backend)) = backend("fallback-document") else {
        return;
    };
    backend.last_resident.insert(
        (1, 0, 0, 0),
        TileKey {
            layer: 1,
            block: 1,
            lod: 0,
            tx: 0,
            ty: 0,
        },
    );
    backend.clear_resident_fallbacks();
    assert!(backend.last_resident.is_empty());
}

#[test]
fn a_blank_tile_never_reads_a_reused_slice() {
    let Some((_device, mut backend)) = backend("blank-reuse") else {
        return;
    };
    backend.pool = TilePool::new(1);
    let mut frame = TestFrame::new(viewport());
    frame.push(layer(256, 256, BlendMode::Normal, 255), 1, 1);
    // The bottom layer as the active one keeps the below-layer cache from
    // serving a stored copy instead of the pool.
    let (painted, _) = compose_and_read(&mut backend, &frame, Some(0));
    assert!(painted.iter().any(|byte| *byte != 0), "the tile painted");
    frame.layers[0].tiles[0] = None;
    let (_, first_blank) = compose_and_read(&mut backend, &frame, Some(0));
    assert_eq!(first_blank.tile_uploads, 0, "a blank tile uploads nothing");
    let (second_blank, _) = compose_and_read(&mut backend, &frame, Some(0));
    assert!(
        second_blank.iter().all(|byte| *byte == 0),
        "a blank tile never samples the slice it reused"
    );
}

#[test]
fn a_layer_past_the_document_edge_does_not_bleed_into_the_pasteboard() {
    let Some((_device, mut backend)) = backend("pasteboard") else {
        return;
    };
    let viewport = Viewport {
        texture_width: 200,
        texture_height: 200,
        document_width: 100,
        document_height: 100,
        page_x: 50.0,
        page_y: 50.0,
        page_width: 100.0,
        page_height: 100.0,
    };
    let mut frame = TestFrame::new(viewport);
    frame.push(layer(100, 100, BlendMode::Normal, 255), 1, 1);
    frame.layers[0].desc.transform = LayerTransform {
        x: -60.0,
        y: -60.0,
        scale_x: 2.0,
        scale_y: 2.0,
        rotation_degrees: 0.0,
        flip_h: false,
        flip_v: false,
    };
    let (gpu, _) = compose_and_read(&mut backend, &frame, None);
    let cpu = reference::render(&frame, frame.viewport);
    for y in 0..200u32 {
        for x in 0..200u32 {
            if (50..150).contains(&x) && (50..150).contains(&y) {
                continue;
            }
            let at = ((y * 200 + x) * 4) as usize;
            assert_eq!(
                &gpu[at..at + 4],
                &[0, 0, 0, 0],
                "pasteboard pixel ({x}, {y}) stays clear"
            );
            assert_eq!(
                &cpu[at..at + 4],
                &[0, 0, 0, 0],
                "the reference clips pasteboard pixel ({x}, {y})"
            );
        }
    }
    let inside = ((100 * 200 + 100) * 4) as usize;
    assert!(
        gpu[inside..inside + 4].iter().any(|byte| *byte != 0),
        "the shifted layer still paints inside the document"
    );
}

#[test]
fn an_offscreen_layer_does_not_replace_the_composite() {
    let Some((_device, mut backend)) = backend("offscreen") else {
        return;
    };
    let mut frame = TestFrame::new(viewport());
    frame.push(layer(300, 260, BlendMode::Normal, 255), 2, 2);
    frame.push(layer(64, 64, BlendMode::Normal, 255), 1, 1);
    // Fully outside the visible document: the pass draws nothing.
    frame.layers[1].desc.transform.x = -1000.0;
    frame.layers[1].desc.transform.y = -1000.0;
    let (gpu, _) = compose_and_read(&mut backend, &frame, None);
    let cpu = reference::render(&frame, frame.viewport);
    assert_parity("offscreen", &gpu, &cpu);
}

#[test]
fn a_layer_larger_than_the_pool_is_refused_instead_of_aliased() {
    let Some((_device, mut backend)) = backend("pool-alias") else {
        return;
    };
    backend.pool = TilePool::new(1);
    let mut frame = TestFrame::new(viewport());
    frame.push(layer(512, 256, BlendMode::Normal, 255), 2, 1);
    assert!(matches!(
        backend.compose(&frame, frame.viewport, None),
        Err(GpuError::NoTextureBudget)
    ));
}

#[test]
fn a_blank_tile_is_not_deferred_work() {
    let Some((_device, mut backend)) = backend("blank-defer") else {
        return;
    };
    let mut frame = TestFrame::new(viewport());
    frame.push(layer(300, 260, BlendMode::Normal, 255), 2, 2);
    frame.layers[0].tiles.fill(None);
    backend.set_upload_budget(Duration::ZERO);
    let _ = backend
        .compose(&frame, frame.viewport, None)
        .expect("compose");
    assert!(
        !backend.stats().uploads_deferred,
        "a blank tile needs no upload"
    );
}

#[test]
fn the_below_cache_key_tracks_flips() {
    let Some((_device, backend)) = backend("below-key") else {
        return;
    };
    let mut frame = two_layer_frame(BlendMode::Normal);
    let base = backend.below_cache_key(&frame, frame.viewport, 0, 1);
    frame.layers[0].desc.transform.flip_h = true;
    assert_ne!(
        backend.below_cache_key(&frame, frame.viewport, 0, 1),
        base,
        "flip_h changes the below-layer key"
    );
    frame.layers[0].desc.transform.flip_h = false;
    frame.layers[0].desc.transform.flip_v = true;
    assert_ne!(
        backend.below_cache_key(&frame, frame.viewport, 0, 1),
        base,
        "flip_v changes the below-layer key"
    );
}

#[test]
fn an_adjusted_below_layer_hashes_at_its_effective_lod() {
    let Some((_device, backend)) = backend("below-adjusted-lod") else {
        return;
    };
    let mut frame = two_layer_frame(BlendMode::Normal);
    frame.layers[0].desc.adjustment = BasicAdjustment {
        brightness: 10.0,
        ..BasicAdjustment::NONE
    };
    assert_ne!(
        backend.below_cache_key(&frame, frame.viewport, 1, 1),
        backend.below_cache_key(&frame, frame.viewport, 0, 1),
        "an adjusted layer follows the viewport LOD"
    );
    frame.layers[0].desc.adjustment = BasicAdjustment::NONE;
    assert_ne!(
        backend.below_cache_key(&frame, frame.viewport, 1, 1),
        backend.below_cache_key(&frame, frame.viewport, 0, 1),
        "an unadjusted layer still follows the viewport LOD"
    );
}

#[test]
fn below_cache_reuses_unchanged_layers() {
    let Some((_device, mut backend)) = backend("below") else {
        return;
    };
    let mut frame = two_layer_frame(BlendMode::Normal);
    let (_, first) = compose_and_read(&mut backend, &frame, Some(1));
    assert!(!first.below_cache_hit);
    let (_, second) = compose_and_read(&mut backend, &frame, Some(1));
    assert!(second.below_cache_hit);
    frame.layers[0].tiles[0].as_mut().expect("tile").block_id += 100;
    let (_, third) = compose_and_read(&mut backend, &frame, Some(1));
    assert!(!third.below_cache_hit);
}

#[test]
fn a_deferred_frame_does_not_store_the_below_cache() {
    let Some((_device, mut backend)) = backend("below-defer") else {
        return;
    };
    let mut frame = two_layer_frame(BlendMode::Normal);
    // One complete frame gives the edited tile a resident fallback to defer to.
    let _ = compose_and_read(&mut backend, &frame, Some(1));
    frame.layers[0].tiles[0].as_mut().expect("tile").block_id += 100;
    backend.set_upload_budget(Duration::ZERO);
    let (_, first) = compose_and_read(&mut backend, &frame, Some(1));
    assert!(first.uploads_deferred, "the budget deferred layer 0");
    assert!(
        !first.below_cache_stored,
        "an incomplete below composite is not cached"
    );
    backend.set_upload_budget(Duration::MAX);
    let (gpu, second) = compose_and_read(&mut backend, &frame, Some(1));
    assert!(
        !second.below_cache_hit,
        "the next frame recomposites layer 0"
    );
    assert!(second.tile_uploads > 0, "layer 0 uploads its tiles");
    let cpu = reference::render(&frame, frame.viewport);
    assert_parity("below deferral", &gpu, &cpu);
}

#[test]
fn a_driver_rejected_cache_blob_is_recompiled() {
    let (device, _context) = test_device();
    let cache = scratch_cache("rejected-blob");
    for kernel in Kernel::ALL {
        for target in [VERTEX_TARGET, "ps_4_1", "ps_5_0"] {
            cache
                .store(&kernel.hlsl(), target, b"DXBCnot-a-real-blob")
                .expect("poison");
        }
    }
    if let Err(error) = GpuBackend::with_cache(&device, 1, cache.clone()) {
        panic!("a driver-rejected blob must be a cache miss: {error}");
    }
    let blob = cache
        .load(&Kernel::Vertex.hlsl(), VERTEX_TARGET)
        .expect("rewritten entry");
    assert_ne!(
        blob,
        b"DXBCnot-a-real-blob".to_vec(),
        "the rejected entry was replaced"
    );
}

/// Records the mip levels the backend reads, delegating the pixels.
struct LodRecordingSource {
    frame: TestFrame,
    lods: std::cell::RefCell<Vec<u32>>,
}

impl crate::frame::FrameSource for LodRecordingSource {
    fn layer_count(&self) -> usize {
        self.frame.layer_count()
    }

    fn layer(&self, index: usize) -> LayerDesc {
        self.frame.layer(index)
    }

    fn tile(&self, layer: usize, lod: u32, tx: u32, ty: u32) -> Option<crate::frame::TileData<'_>> {
        self.lods.borrow_mut().push(lod);
        self.frame.tile(layer, lod, tx, ty)
    }

    fn tile_block_id(&self, layer: usize, tx: u32, ty: u32) -> Option<u64> {
        self.frame.tile_block_id(layer, tx, ty)
    }
}

#[test]
fn an_adjusted_layer_matches_the_reference_at_a_coarse_lod() {
    let Some((_device, mut backend)) = backend("adjusted-lod-ref") else {
        return;
    };
    let mut viewport = viewport();
    viewport.page_width = 150.0;
    viewport.page_height = 130.0;
    assert_eq!(crate::lod::select_lod(viewport.scale()), 1);
    let mut frame = TestFrame::new(viewport);
    frame.push(layer(300, 260, BlendMode::Normal, 255), 2, 2);
    frame.layers[0].desc.adjustment = BasicAdjustment {
        brightness: 25.0,
        contrast: 60.0,
        saturation: 20.0,
    };
    let (gpu, _) = compose_and_read(&mut backend, &frame, None);
    let cpu = reference::render(&frame, frame.viewport);
    assert_parity("adjusted lod", &gpu, &cpu);
}

#[test]
fn an_adjusted_layer_follows_viewport_lod() {
    let Some((_device, mut backend)) = backend("adjusted-lod") else {
        return;
    };
    let mut viewport = viewport();
    viewport.page_width = 150.0;
    viewport.page_height = 130.0;
    assert_eq!(crate::lod::select_lod(viewport.scale()), 1);
    let mut frame = TestFrame::new(viewport);
    frame.push(layer(300, 260, BlendMode::Normal, 255), 2, 2);
    frame.layers[0].desc.adjustment = BasicAdjustment {
        brightness: 25.0,
        contrast: 30.0,
        saturation: -10.0,
    };
    let source = LodRecordingSource {
        frame,
        lods: std::cell::RefCell::new(Vec::new()),
    };
    let _ = backend.compose(&source, viewport, None).expect("compose");
    let lods = source.lods.into_inner();
    assert!(!lods.is_empty(), "the layer was read");
    assert!(
        lods.iter().all(|lod| *lod == 1),
        "an adjusted layer follows the viewport LOD: {lods:?}"
    );
}

#[test]
fn an_adjusted_eight_k_layer_at_fit_zoom_fits_a_512_slice_pool() {
    let Some((_device, mut backend)) = backend("adjusted-8k-fit") else {
        return;
    };
    backend.pool = TilePool::new(512);
    let mut source = BenchSource::new(1);
    source.layers[0].adjustment = BasicAdjustment {
        brightness: 20.0,
        contrast: 15.0,
        saturation: -5.0,
    };
    let viewport = bench_viewport(true);
    assert_eq!(crate::lod::select_lod(viewport.scale()), 3);
    backend
        .compose(&source, viewport, None)
        .expect("8K adjusted fit layer fits inside 512 slices");
    assert!(backend.stats().tiles_resident <= 16);
}

#[test]
fn a_layer_exceeding_max_tiles_is_refused() {
    let Some((_device, mut backend)) = backend("max-tiles") else {
        return;
    };
    let mut frame = TestFrame::new(viewport());
    frame.layers.push(crate::frame::tests::TestLayer {
        desc: layer(MAX_TILES * 256 + 1, 16, BlendMode::Normal, 255),
        tiles: Vec::new(),
        mask_tiles: Vec::new(),
    });
    let err = backend
        .compose(&frame, frame.viewport, None)
        .err()
        .expect("oversized layer must be refused");
    assert!(
        matches!(err, GpuError::TextureTooLarge { .. }),
        "unexpected error: {err}"
    );
    assert!(
        crate::shader_asm::composite_hlsl().contains("tile.x >= 64u || tile.y >= 64u"),
        "shader bounds guard missing"
    );
}

#[test]
fn compose_restores_the_prior_rasterizer_state() {
    let Some((device, mut backend)) = backend("restore-rs") else {
        return;
    };
    let desc = D3D11_RASTERIZER_DESC {
        FillMode: D3D11_FILL_SOLID,
        CullMode: D3D11_CULL_NONE,
        FrontCounterClockwise: windows::core::BOOL(0),
        DepthBias: 0,
        DepthBiasClamp: 0.0,
        SlopeScaledDepthBias: 0.0,
        DepthClipEnable: windows::core::BOOL(1),
        ScissorEnable: windows::core::BOOL(0),
        MultisampleEnable: windows::core::BOOL(1),
        AntialiasedLineEnable: windows::core::BOOL(0),
    };
    let mut host_rs = None;
    unsafe { device.CreateRasterizerState(&desc, Some(&mut host_rs)) }.expect("host rs");
    let host_rs = host_rs.expect("host rs");
    unsafe {
        backend.context.RSSetState(&host_rs);
    }
    let frame = two_layer_frame(BlendMode::Normal);
    let _ = backend
        .compose(&frame, frame.viewport, None)
        .expect("compose");
    let after_rs = unsafe { backend.context.RSGetState() }.ok();
    assert_eq!(after_rs.as_ref(), Some(&host_rs));
}

#[test]
fn below_cache_reuses_texture_across_viewport_misses() {
    let Some((_device, mut backend)) = backend("below-reuse") else {
        return;
    };
    let mut frame = two_layer_frame(BlendMode::Normal);
    let _ = compose_and_read(&mut backend, &frame, Some(1));
    let first_ptr = backend
        .below
        .as_ref()
        .expect("below cache stored")
        .texture
        .as_raw();
    frame.viewport.page_x += 12.0;
    let (_, stats) = compose_and_read(&mut backend, &frame, Some(1));
    assert!(!stats.below_cache_hit);
    assert!(stats.below_cache_stored);
    let second_ptr = backend
        .below
        .as_ref()
        .expect("below cache reused")
        .texture
        .as_raw();
    assert_eq!(first_ptr, second_ptr);
}

/// A synthetic 8K source for the submit benchmark: one shared tile per mip
/// level, so memory stays flat while the pool sees a full tile grid.
struct BenchSource {
    layers: Vec<LayerDesc>,
    mips: Vec<Vec<u8>>,
    opacity: std::cell::Cell<u8>,
}

impl BenchSource {
    fn new(count: usize) -> Self {
        let mips = (0..=3)
            .map(|lod| {
                let edge = (256u32 >> lod) as usize;
                let mut bytes = vec![0u8; edge * edge * 4];
                for (index, px) in bytes.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                    *px = [
                        (index % edge) as u8,
                        (index / edge) as u8,
                        ((index * 7) % 256) as u8,
                        255,
                    ];
                }
                bytes
            })
            .collect();
        let layers = (0..count)
            .map(|index| LayerDesc {
                uid: index as u64 + 1,
                width: 8192,
                height: 8192,
                opacity: 255,
                blend: [
                    BlendMode::Multiply,
                    BlendMode::Overlay,
                    BlendMode::SoftLight,
                ][index % 3],
                // An adjusted layer pins LOD 0, and an 8K fit layer then needs
                // every pool slice; the adjustment path has its own parity
                // tests, so this workload measures blends and transforms.
                adjustment: BasicAdjustment::NONE,
                transform: LayerTransform::IDENTITY,
                visible: true,
                mask: None,
                clipping_mask: false,
            })
            .collect();
        Self {
            layers,
            mips,
            opacity: std::cell::Cell::new(255),
        }
    }
}

impl crate::frame::FrameSource for BenchSource {
    fn layer_count(&self) -> usize {
        self.layers.len()
    }

    fn layer(&self, index: usize) -> LayerDesc {
        let mut layer = self.layers[index];
        layer.opacity = self.opacity.get();
        layer
    }

    fn tile(&self, layer: usize, lod: u32, tx: u32, ty: u32) -> Option<crate::frame::TileData<'_>> {
        let edge = 256u32 >> lod;
        Some(crate::frame::TileData {
            block_id: ((layer as u64) << 40) | ((ty as u64) << 20) | tx as u64,
            width: edge,
            height: edge,
            pixels: self.mips.get(lod as usize)?,
        })
    }
}

fn percentile(samples: &mut [Duration], percent: usize) -> Duration {
    samples.sort();
    let index = (samples.len() * percent / 100).min(samples.len().saturating_sub(1));
    samples[index]
}

fn bench_viewport(fit: bool) -> Viewport {
    if fit {
        Viewport {
            texture_width: 1366,
            texture_height: 820,
            document_width: 8192,
            document_height: 8192,
            page_x: 283.0,
            page_y: 0.0,
            page_width: 800.0,
            page_height: 800.0,
        }
    } else {
        Viewport {
            texture_width: 1366,
            texture_height: 820,
            document_width: 8192,
            document_height: 8192,
            page_x: 0.0,
            page_y: 0.0,
            page_width: 8192.0,
            page_height: 8192.0,
        }
    }
}

#[test]
#[ignore = "benchmark; run with --ignored --nocapture"]
fn bench_gpu_submit_eight_k() {
    let Some((_device, mut backend)) = backend("bench") else {
        return;
    };
    backend.set_upload_budget(Duration::MAX);
    println!(
        "lod fit={} 100%={}",
        crate::lod::select_lod(800.0 / 8192.0),
        0
    );
    for layers in [3usize, 10] {
        for fit in [true, false] {
            let source = BenchSource::new(layers);
            let viewport = bench_viewport(fit);
            // Warm the pool so the measurement is steady state. The bottom
            // layer is active so every layer pass is submitted instead of the
            // cached full stack being presented.
            let _ = backend
                .compose(&source, viewport, Some(0))
                .expect("warm-up");
            let mut samples = Vec::with_capacity(30);
            for _ in 0..30 {
                let start = Instant::now();
                let _ = backend
                    .compose(&source, viewport, Some(0))
                    .expect("compose");
                samples.push(start.elapsed());
            }
            let median = percentile(&mut samples.clone(), 50);
            let p95 = percentile(&mut samples, 95);
            println!(
                "layers={layers} fit={fit}: gpu_submit median={median:?} p95={p95:?} resident={}",
                backend.stats().tiles_resident
            );

            let mut drag_uploads = 0;
            for step in 0..30 {
                source.opacity.set(254 - step as u8);
                let _ = backend.compose(&source, viewport, Some(0)).expect("drag");
                drag_uploads += backend.stats().tile_uploads;
            }
            println!("layers={layers} fit={fit}: tile_uploads_during_drag={drag_uploads}");
            assert_eq!(drag_uploads, 0, "an opacity drag uploads no tiles");
        }
    }
}

#[test]
fn parameter_changes_upload_no_tiles() {
    let Some((_device, mut backend)) = backend("params") else {
        return;
    };
    let mut frame = two_layer_frame(BlendMode::Multiply);
    let (_, first) = compose_and_read(&mut backend, &frame, None);
    assert!(first.tile_uploads > 0);
    frame.layers[1].desc.adjustment = BasicAdjustment {
        brightness: 25.0,
        contrast: -10.0,
        saturation: 60.0,
    };
    frame.layers[1].desc.opacity = 120;
    let (_, second) = compose_and_read(&mut backend, &frame, None);
    assert_eq!(
        second.tile_uploads, 0,
        "parameters live in the constant buffer"
    );
}

#[test]
fn the_ps_4_1_profile_matches_the_reference() {
    let Some((device, mut backend)) = backend("ps41") else {
        return;
    };
    let cache = scratch_cache("ps41-compile");
    let composite =
        compile_shader(Kernel::CompositeTile, "ps_4_1", &cache).expect("composite ps_4_1");
    backend.composite_shader = create_pixel_shader(&device, &composite).expect("composite shader");

    for mode in BlendMode::ALL {
        let frame = two_layer_frame(mode);
        let (gpu, _) = compose_and_read(&mut backend, &frame, None);
        let cpu = reference::render(&frame, frame.viewport);
        assert_parity(&format!("ps_4_1 blend {mode:?}"), &gpu, &cpu);
    }

    let mut adjusted = TestFrame::new(viewport());
    adjusted.push(layer(300, 260, BlendMode::Normal, 255), 2, 2);
    adjusted.layers[0].desc.adjustment = BasicAdjustment {
        brightness: -50.0,
        contrast: 100.0,
        saturation: 50.0,
    };
    let (gpu, _) = compose_and_read(&mut backend, &adjusted, None);
    assert_parity(
        "ps_4_1 adjustment",
        &gpu,
        &reference::render(&adjusted, adjusted.viewport),
    );

    // 300x260 is not a tile multiple, so the edge slices are clipped.
    let mut edges = TestFrame::new(viewport());
    edges.push(layer(300, 260, BlendMode::Multiply, 180), 2, 2);
    let (gpu, _) = compose_and_read(&mut backend, &edges, None);
    assert_parity(
        "ps_4_1 edges",
        &gpu,
        &reference::render(&edges, edges.viewport),
    );

    let mut transformed = TestFrame::new(viewport());
    transformed.push(layer(300, 260, BlendMode::Normal, 255), 2, 2);
    transformed.layers[0].desc.transform = LayerTransform {
        x: 20.0,
        y: -10.0,
        scale_x: 1.3,
        scale_y: 0.7,
        rotation_degrees: 30.0,
        flip_h: true,
        flip_v: true,
    };
    let (gpu, _) = compose_and_read(&mut backend, &transformed, None);
    assert_parity(
        "ps_4_1 transform",
        &gpu,
        &reference::render(&transformed, transformed.viewport),
    );
}
