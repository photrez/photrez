use super::*;
use std::rc::Rc;

fn identity() -> photrez_core::document::content::Transform2D {
    photrez_core::document::content::Transform2D {
        x: 0.0,
        y: 0.0,
        scale_x: 1.0,
        scale_y: 1.0,
        rotation: 0.0,
        flip_h: false,
        flip_v: false,
    }
}

fn target() -> BrushTarget {
    BrushTarget {
        doc_id: "doc".into(),
        layer_id: "layer".into(),
        width: 1,
        height: 1,
        transform: identity(),
        is_background: false,
    }
}

fn stroke() -> BrushStroke {
    brush::begin_stroke(
        target(),
        0.0,
        0.0,
        4.0,
        false,
        1.0,
        Rc::new(brush::build_tip(4.0, 1.0, [255, 0, 0, 255])),
    )
}

#[test]
fn secondary_modifier_follows_the_platform() {
    let control = gpui_kit::Modifiers {
        control: true,
        ..Default::default()
    };
    assert!(secondary(&control, false));
    assert!(secondary(&control, true), "macOS keeps Control too");

    let command = gpui_kit::Modifiers {
        platform: true,
        ..Default::default()
    };
    assert!(
        !secondary(&command, false),
        "the Windows key is not primary"
    );
    assert!(secondary(&command, true), "macOS uses Command");

    assert!(!secondary(&gpui_kit::Modifiers::default(), true));

    let alt = gpui_kit::Modifiers {
        alt: true,
        ..Default::default()
    };
    assert!(shortcut_chord(&alt, false));
    assert!(shortcut_chord(&alt, true));
    assert!(!shortcut_chord(&gpui_kit::Modifiers::default(), true));
    let shift = gpui_kit::Modifiers {
        shift: true,
        ..Default::default()
    };
    assert!(!shortcut_chord(&shift, true), "Shift types text");
}

#[test]
fn gesture_lifecycle_reaches_cleanup_and_idle() {
    let mut input = InputState::new();
    assert_eq!(input.phase(), GesturePhase::Idle);
    assert!(input.begin_brush(stroke()));
    assert_eq!(input.phase(), GesturePhase::Action);
    assert!(input.update_brush(2.0, 0.0) > 0);
    let stroke = input.finish_brush().expect("action phase commits");
    assert!(stroke.dabs.len() >= 2, "the move must add dabs");
    assert_eq!(input.phase(), GesturePhase::Committed);
    assert!(input.cleanup());
    assert_eq!(input.phase(), GesturePhase::Idle);
}

#[test]
fn out_of_order_transitions_are_refused() {
    let mut input = InputState::new();
    assert!(!input.cleanup(), "cleanup cannot run from idle");
    assert!(input.finish_brush().is_none(), "idle has no stroke");
    assert!(input.begin_brush(stroke()));
    assert!(!input.begin_brush(stroke()), "a second down is refused");
    assert_eq!(input.phase(), GesturePhase::Action);
}

#[test]
fn cancel_drops_the_stroke_and_allows_a_new_one() {
    let mut input = InputState::new();
    assert!(input.begin_brush(stroke()));
    assert!(input.update_brush(2.0, 0.0) > 0);
    input.cancel();
    assert_eq!(input.phase(), GesturePhase::Idle);
    assert!(!input.has_active_brush());
    assert!(
        input.begin_brush(stroke()),
        "a new gesture starts after cancel"
    );
}

#[test]
fn cursor_policy_covers_all_tools() {
    for (tool, expected) in [
        (ToolId::Move, CursorPolicy::SystemDefault),
        (ToolId::Selection, CursorPolicy::Crosshair),
        (ToolId::Crop, CursorPolicy::Crosshair),
        (ToolId::Eyedropper, CursorPolicy::Crosshair),
        (ToolId::Brush, CursorPolicy::SystemDefault),
        (ToolId::Eraser, CursorPolicy::SystemDefault),
        (ToolId::PaintBucket, CursorPolicy::Crosshair),
        (ToolId::Gradient, CursorPolicy::Crosshair),
        (ToolId::Shape, CursorPolicy::Crosshair),
        (ToolId::Text, CursorPolicy::Text),
    ] {
        assert_eq!(
            cursor_policy_for_tool(tool),
            expected,
            "cursor for {tool:?}"
        );
    }
}

#[test]
fn cursor_branch_table_covers_reachable_states() {
    use CursorPolicy::*;
    use GesturePhase::{Action, Idle};
    let context = |tool, phase, layer_locked, layer_paintable| CursorContext {
        tool,
        phase,
        layer_locked,
        layer_paintable,
        layer_hidden: false,
        eraser_transparency_blocked: false,
        dragging: false,
        cloning: false,
    };
    // Alt held during a Move drag is the clone affordance; Alt on its own, with
    // no gesture running, changes nothing.
    let alt = |tool, phase, cloning| CursorContext {
        tool,
        phase,
        layer_locked: false,
        layer_paintable: true,
        layer_hidden: false,
        eraser_transparency_blocked: false,
        dragging: false,
        cloning,
    };
    let drag = |tool, alt_held| CursorContext {
        tool,
        phase: GesturePhase::Idle,
        layer_locked: false,
        layer_paintable: true,
        layer_hidden: false,
        eraser_transparency_blocked: false,
        dragging: true,
        cloning: alt_held,
    };
    for (ctx, expected) in [
        (alt(ToolId::Move, Action, true), Cloning),
        (alt(ToolId::Move, Idle, true), SystemDefault),
        (alt(ToolId::Selection, Action, true), Crosshair),
        (drag(ToolId::Move, true), Cloning),
        (drag(ToolId::Move, false), Grabbing),
        (drag(ToolId::Selection, true), Crosshair),
        (context(ToolId::Move, Idle, false, true), SystemDefault),
        (context(ToolId::Move, Action, false, true), Grabbing),
        // Moving a locked layer keeps the system default, not the block cursor.
        (context(ToolId::Move, Idle, true, true), SystemDefault),
        (context(ToolId::Selection, Idle, false, true), Crosshair),
        (context(ToolId::Crop, Idle, false, true), Crosshair),
        (context(ToolId::Eyedropper, Idle, false, true), Crosshair),
        (context(ToolId::Brush, Idle, false, true), SystemDefault),
        (context(ToolId::Eraser, Idle, false, true), SystemDefault),
        (context(ToolId::PaintBucket, Idle, false, true), Crosshair),
        (context(ToolId::Gradient, Idle, false, true), Crosshair),
        (context(ToolId::Shape, Idle, false, true), Crosshair),
        (context(ToolId::Text, Idle, false, true), Text),
        // Write tools refuse a locked or non-raster layer.
        (context(ToolId::Brush, Idle, true, true), NotAllowed),
        (context(ToolId::Eraser, Action, true, true), NotAllowed),
        (context(ToolId::PaintBucket, Idle, false, false), NotAllowed),
        (context(ToolId::Gradient, Idle, true, true), NotAllowed),
        // Read-only and layer-creating tools are not gated by the selection.
        (context(ToolId::Eyedropper, Idle, true, true), Crosshair),
        (context(ToolId::Selection, Action, true, true), Crosshair),
        (context(ToolId::Shape, Idle, true, false), Crosshair),
        (context(ToolId::Text, Idle, true, true), Text),
    ] {
        assert_eq!(
            cursor_policy_for_context(ctx),
            expected,
            "cursor for {ctx:?}"
        );
    }
}

#[test]
fn scaled_preview_renders_the_scaled_tip_not_its_corner() {
    let size = 1000.0;
    let stroke = brush::begin_stroke(
        BrushTarget {
            doc_id: "doc".into(),
            layer_id: "layer".into(),
            width: 1024,
            height: 1024,
            transform: identity(),
            is_background: false,
        },
        512.0,
        512.0,
        size,
        false,
        1.0,
        Rc::new(brush::build_tip(size, 1.0, [255, 0, 0, 255])),
    );
    let layer = vec![0; 1024 * 1024 * 4];
    let patches = scaled_preview_patches(
        PreviewBase::document(&layer, 1024, 1024),
        &stroke.dabs,
        &stroke.tip,
        stroke.eraser,
        0.1,
        256,
    )
    .expect("preview succeeds");
    let patch = patches
        .iter()
        .find(|patch| {
            512 >= patch.doc_x
                && 512 < patch.doc_x + patch.doc_width
                && 512 >= patch.doc_y
                && 512 < patch.doc_y + patch.doc_height
        })
        .expect("the dab centre is inside a patch");
    assert!(patch.image_width <= 256 && patch.image_height <= 256);
    let centre = preview_pixel(patch, 512, 512);
    assert!(
        centre[3] > 200,
        "the dab centre must be painted, got alpha {}",
        centre[3]
    );
    // A full-disc preview is transparent here; sampling only the tip's
    // top-left corner (the pre-fix behaviour) leaves this pixel opaque.
    let corner = preview_pixel(patch, 910, 910);
    assert_eq!(
        corner[3], 0,
        "the stamp corner must stay outside the disc, got alpha {}",
        corner[3]
    );
}

fn preview_pixel(patch: &ScaledPreviewPatch, doc_x: u32, doc_y: u32) -> [u8; 4] {
    let image_x =
        ((doc_x - patch.doc_x) as f64 * patch.image_width as f64 / patch.doc_width as f64).floor();
    let image_y = ((doc_y - patch.doc_y) as f64 * patch.image_height as f64
        / patch.doc_height as f64)
        .floor();
    let index = (image_y as usize * patch.image_width as usize + image_x as usize) * 4;
    [
        patch.data[index],
        patch.data[index + 1],
        patch.data[index + 2],
        patch.data[index + 3],
    ]
}

#[test]
fn tip_cache_reuses_the_same_settings_and_rebuilds_on_change() {
    let mut cache = BrushTipCache::default();
    let first = cache.get(40.0, 0.8, [255, 0, 0, 255]);
    let again = cache.get(40.0, 0.8, [255, 0, 0, 255]);
    assert!(Rc::ptr_eq(&first, &again));
    let other_size = cache.get(41.0, 0.8, [255, 0, 0, 255]);
    assert!(!Rc::ptr_eq(&first, &other_size));
    let other_color = cache.get(41.0, 0.8, [0, 255, 0, 255]);
    assert!(!Rc::ptr_eq(&other_size, &other_color));
}

#[test]
fn scaled_preview_respects_cap_and_document_bounds() {
    let mut stroke = brush::begin_stroke(
        BrushTarget {
            doc_id: "doc".into(),
            layer_id: "layer".into(),
            width: 8,
            height: 8,
            transform: identity(),
            is_background: false,
        },
        2.0,
        2.0,
        4.0,
        false,
        1.0,
        Rc::new(brush::build_tip(4.0, 1.0, [255, 0, 0, 255])),
    );
    stroke.dabs.push(RasterDab {
        x: 4.5,
        y: 4.5,
        alpha: 1.0,
    });
    stroke.dabs.push(RasterDab {
        x: 5.5,
        y: 5.0,
        alpha: 1.0,
    });
    let layer = vec![0; 8 * 8 * 4];
    let patches = scaled_preview_patches(
        PreviewBase::document(&layer, 8, 8),
        &stroke.dabs,
        &stroke.tip,
        stroke.eraser,
        0.5,
        256,
    )
    .expect("preview succeeds");
    assert!(!patches.is_empty(), "preview must produce patches");
    for patch in patches {
        assert!(patch.image_width <= 256 && patch.image_height <= 256);
        assert!(patch.doc_width >= 1 && patch.doc_height >= 1);
        assert!(patch.doc_x + patch.doc_width <= 8);
        assert!(patch.doc_y + patch.doc_height <= 8);
        assert_eq!(
            patch.data.len(),
            patch.image_width as usize * patch.image_height as usize * 4
        );
    }
}

#[test]
fn region_preview_matches_the_document_preview_for_the_same_crop() {
    let mut stroke = brush::begin_stroke(
        BrushTarget {
            doc_id: "doc".into(),
            layer_id: "layer".into(),
            width: 64,
            height: 64,
            transform: identity(),
            is_background: false,
        },
        30.0,
        30.0,
        6.0,
        false,
        1.0,
        Rc::new(brush::build_tip(6.0, 1.0, [255, 0, 0, 255])),
    );
    stroke.dabs.push(RasterDab {
        x: 34.5,
        y: 31.0,
        alpha: 1.0,
    });
    let mut document = Vec::with_capacity(64 * 64 * 4);
    for _ in 0..64 * 64 {
        document.extend_from_slice(&[10, 20, 30, 255]);
    }
    let rect = preview_rect(&stroke.dabs, &stroke.tip, 64, 64)
        .expect("rect computes")
        .expect("the stroke has dabs");
    assert!(rect.x + rect.width <= 64 && rect.y + rect.height <= 64);

    let whole = scaled_preview_patches(
        PreviewBase::document(&document, 64, 64),
        &stroke.dabs,
        &stroke.tip,
        stroke.eraser,
        0.5,
        256,
    )
    .expect("document preview");
    let mut region = Vec::with_capacity(rect.width as usize * rect.height as usize * 4);
    for y in rect.y..rect.y + rect.height {
        let start = ((y as usize * 64) + rect.x as usize) * 4;
        let end = start + rect.width as usize * 4;
        region.extend_from_slice(&document[start..end]);
    }
    let crop = scaled_preview_patches(
        PreviewBase::region(&region, rect, 64, 64),
        &stroke.dabs,
        &stroke.tip,
        stroke.eraser,
        0.5,
        256,
    )
    .expect("region preview");

    assert!(!whole.is_empty(), "the stroke must produce preview pixels");
    assert_eq!(whole.len(), crop.len());
    for (document_patch, region_patch) in whole.iter().zip(&crop) {
        assert_eq!(
            (
                document_patch.doc_x,
                document_patch.doc_y,
                document_patch.doc_width,
                document_patch.doc_height
            ),
            (
                region_patch.doc_x,
                region_patch.doc_y,
                region_patch.doc_width,
                region_patch.doc_height
            )
        );
        assert_eq!(
            (document_patch.image_width, document_patch.image_height),
            (region_patch.image_width, region_patch.image_height)
        );
        assert_eq!(document_patch.data, region_patch.data);
    }
}

#[test]
fn region_preview_rejects_a_base_that_does_not_cover_the_crop() {
    let stroke = brush::begin_stroke(
        BrushTarget {
            doc_id: "doc".into(),
            layer_id: "layer".into(),
            width: 64,
            height: 64,
            transform: identity(),
            is_background: false,
        },
        32.0,
        32.0,
        6.0,
        false,
        1.0,
        Rc::new(brush::build_tip(6.0, 1.0, [255, 0, 0, 255])),
    );
    let slim = vec![0u8; 4 * 4 * 4];
    let error = scaled_preview_patches(
        PreviewBase::region(
            &slim,
            PreviewRect {
                x: 0,
                y: 0,
                width: 4,
                height: 4,
            },
            64,
            64,
        ),
        &stroke.dabs,
        &stroke.tip,
        stroke.eraser,
        1.0,
        256,
    )
    .expect_err("a 4x4 base cannot cover a stroke near the document centre");
    assert_eq!(error, "preview base does not cover the stroke crop");
}

#[test]
fn parallel_downsample_matches_the_row_reference() {
    let (sw, sh) = (512usize, 512usize);
    let mut source = Vec::with_capacity(sw * sh * 4);
    for y in 0..sh {
        for x in 0..sw {
            source.extend_from_slice(&[
                (x % 251) as u8,
                (y % 241) as u8,
                ((x + y) % 233) as u8,
                if (x + y) % 5 == 0 { 77 } else { 255 },
            ]);
        }
    }
    let (ow, oh) = (256usize, 256usize);
    let got = downsample_premultiplied(&source, sw, sh, 0, 0, sw, sh, ow, oh)
        .expect("parallel downsample");
    let mut expected = Vec::with_capacity(ow * oh * 4);
    for oy in 0..oh {
        let sy0 = (oy * sh) / oh;
        let sy1 = (((oy + 1) * sh) / oh).max(sy0 + 1).min(sh);
        for ox in 0..ow {
            let sx0 = (ox * sw) / ow;
            let sx1 = (((ox + 1) * sw) / ow).max(sx0 + 1).min(sw);
            let (mut red, mut green, mut blue, mut alpha, mut count) =
                (0u64, 0u64, 0u64, 0u64, 0u64);
            for sy in sy0..sy1 {
                for sx in sx0..sx1 {
                    let index = (sy * sw + sx) * 4;
                    let a = source[index + 3] as u64;
                    if a != 0 {
                        let half = a / 2;
                        red += (source[index] as u64 * a + half) / 255;
                        green += (source[index + 1] as u64 * a + half) / 255;
                        blue += (source[index + 2] as u64 * a + half) / 255;
                        alpha += a;
                    }
                    count += 1;
                }
            }
            expected.extend_from_slice(&[
                red.checked_div(count).unwrap_or(0) as u8,
                green.checked_div(count).unwrap_or(0) as u8,
                blue.checked_div(count).unwrap_or(0) as u8,
                alpha.checked_div(count).unwrap_or(0) as u8,
            ]);
        }
    }
    assert_eq!(got, expected);
}

#[test]
fn tile_downsample_matches_the_row_downsample() {
    let (sw, sh) = (600usize, 300usize);
    let mut source = Vec::with_capacity(sw * sh * 4);
    for y in 0..sh {
        for x in 0..sw {
            source.extend_from_slice(&[
                (x * 255 / sw) as u8,
                (y * 255 / sh) as u8,
                ((x + y) * 255 / (sw + sh)) as u8,
                (64 + x * 191 / sw) as u8,
            ]);
        }
    }
    let grid =
        photrez_core::raster::state_node::TileGrid::from_row_major(sw as u32, sh as u32, &source);
    // At or above 1:1 the mip level is LOD 0, so the paths must agree exactly.
    for (ow, oh) in [(600usize, 300usize), (601, 301)] {
        let rows = downsample_premultiplied(&source, sw, sh, 0, 0, sw, sh, ow, oh)
            .expect("row downsample");
        let tiles = downsample_premultiplied_tiles(&grid, ow, oh).expect("tile downsample");
        assert_eq!(rows, tiles, "{ow}x{oh} preview bytes");
    }
    // Scaled-down previews read mips: a level round-trips through straight
    // alpha, so the box average can move by a couple of LSB.
    for (ow, oh) in [(300usize, 150usize), (64, 32)] {
        let rows = downsample_premultiplied(&source, sw, sh, 0, 0, sw, sh, ow, oh)
            .expect("row downsample");
        let tiles = downsample_premultiplied_tiles(&grid, ow, oh).expect("tile downsample");
        assert_eq!(rows.len(), tiles.len());
        let lod = preview_lod_for_scale((ow as f64 / sw as f64).max(oh as f64 / sh as f64));
        // Each mip level round-trips through straight alpha, so allow one LSB
        // per level against the exact LOD 0 box.
        let tolerance = if lod == 0 { 1u8 } else { (lod + 1) as u8 };
        for (index, (exact, mip)) in rows.iter().zip(&tiles).enumerate() {
            assert!(
                exact.abs_diff(*mip) <= tolerance,
                "{ow}x{oh} lod {lod} channel {index}: {exact} vs {mip}"
            );
        }
    }
}

#[test]
fn preview_lod_is_the_coarsest_level_that_still_covers_a_pixel() {
    for (scale, expected) in [
        (1.0, 0),
        (0.51, 0),
        (0.5, 1),
        (0.49, 1),
        (0.25, 2),
        (0.2, 2),
        (0.125, 3),
        (0.1, 3),
    ] {
        assert_eq!(preview_lod_for_scale(scale), expected, "scale {scale}");
    }
    assert_eq!(preview_lod_for_scale(0.0), 0, "a zero scale stays at LOD 0");
    assert_eq!(preview_lod_for_scale(f64::NAN), 0);
}

#[test]
fn mip_downsample_reads_no_bytes_from_blank_tiles() {
    let mut grid = photrez_core::raster::state_node::TileGrid::new(1024, 1024);
    let data: Vec<u8> = (0..256 * 256 * 4).map(|i| (i % 200 + 1) as u8).collect();
    grid.write_region(0, 0, 256, 256, &data);
    let out = downsample_premultiplied_tiles(&grid, 64, 64).expect("downsample");
    assert_eq!(out.len(), 64 * 64 * 4);
    let painted_mips = grid.tile_block(0, 0).expect("painted tile").mip_bytes();
    assert!(painted_mips > 0, "the painted tile built mips");
    assert_eq!(grid.mip_bytes(), painted_mips, "blank tiles hold no mips");
}

#[test]
fn mip_downsample_reuses_untouched_tile_mips_after_an_edit() {
    let (w, h) = (512u32, 512u32);
    let source: Vec<u8> = (0..(w * h * 4) as usize).map(|i| (i % 251) as u8).collect();
    let mut layer = photrez_core::raster::layer::PixelLayer::new(w, h, source);
    downsample_premultiplied_tiles(layer.grid(), 128, 128).expect("first downsample");
    let untouched = layer.grid().tile_block(1, 1).expect("tile").clone();
    assert!(untouched.mip_initialized(1), "the first pass built the mip");
    layer.cow_batch(
        &[photrez_core::raster::state_node::RegionChange::new(
            0,
            0,
            8,
            8,
            vec![9u8; 8 * 8 * 4],
        )],
        0,
    );
    let current = layer.current_state();
    let untouched_after = current.grid.tile_block(1, 1).expect("untouched tile");
    assert!(std::sync::Arc::ptr_eq(&untouched, untouched_after));
    assert!(
        untouched_after.mip_initialized(1),
        "the untouched tile keeps its mip"
    );
    assert!(
        !current
            .grid
            .tile_block(0, 0)
            .expect("edited tile")
            .mip_initialized(1),
        "the edited tile starts from fresh bytes"
    );
}

/// 8K preview kernel A/B: the same box loop over LOD 0 against the mip-aware
/// loop, serial and with the production band split. Run with
/// `cargo test -p photrez measure_8k_viewport_downsample -- --ignored --nocapture`.
#[test]
#[ignore = "measurement: 8K preview downsample"]
fn measure_8k_viewport_downsample() {
    use std::time::Instant;
    let (w, h) = (8192u32, 8192u32);
    let mut grid = photrez_core::raster::state_node::TileGrid::new(w, h);
    let tile: Vec<u8> = (0..256 * 256 * 4)
        .map(|i| match i % 4 {
            3 => (60 + (i / 4) % 190) as u8,
            _ => (i % 251) as u8,
        })
        .collect();
    for ty in 0..grid.tiles_h() {
        for tx in 0..grid.tiles_w() {
            grid.write_region(tx * 256, ty * 256, 256, 256, &tile);
        }
    }
    let (ow, oh) = (1920usize, 1080usize);
    let source = DownsampleSource::Tiles(&grid);
    let serial = |lod: u32| {
        let source = &source;
        let start = Instant::now();
        let mut out = vec![0u8; ow * oh * 4];
        for (oy, row) in out.chunks_mut(ow * 4).enumerate() {
            downsample_row_at(
                source, w as usize, 0, 0, w as usize, h as usize, ow, oh, lod, oy, row,
            );
        }
        (start.elapsed(), out)
    };
    // The exact band split `downsample_source` uses, so the before number is
    // the old production shape.
    let parallel = |lod: u32| {
        let source = &source;
        let start = Instant::now();
        let row_bytes = ow * 4;
        let mut out = vec![0u8; oh * row_bytes];
        let workers = std::thread::available_parallelism()
            .map(|count| count.get())
            .unwrap_or(1)
            .min(DOWNSAMPLE_MAX_WORKERS)
            .min(oh)
            .max(1);
        let band_rows = oh.div_ceil(workers);
        std::thread::scope(|scope| {
            for (band_index, band) in out.chunks_mut(band_rows * row_bytes).enumerate() {
                let first_row = band_index * band_rows;
                scope.spawn(move || {
                    for (row_index, row) in band.chunks_mut(row_bytes).enumerate() {
                        downsample_row_at(
                            source,
                            w as usize,
                            0,
                            0,
                            w as usize,
                            h as usize,
                            ow,
                            oh,
                            lod,
                            first_row + row_index,
                            row,
                        );
                    }
                });
            }
        });
        (start.elapsed(), out)
    };
    // Warm the mip chain so the timed mip passes measure reuse, not the build.
    downsample_premultiplied_tiles(&grid, ow, oh).expect("warm mips");
    let (serial0, _) = serial(0);
    let (serial2, _) = serial(2);
    let (parallel0, _) = parallel(0);
    let (parallel2, _) = parallel(2);
    let start = Instant::now();
    let production = downsample_premultiplied_tiles(&grid, ow, oh).expect("production");
    let production_time = start.elapsed();
    println!(
        "8K -> 1920x1080: serial LOD0 {serial0:?} / LOD2 {serial2:?}; parallel LOD0 {parallel0:?} / LOD2 {parallel2:?}; production {production_time:?}; mip bytes {}",
        grid.mip_bytes()
    );
    assert_eq!(production.len(), ow * oh * 4);
}
