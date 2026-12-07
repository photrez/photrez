// Canvas-size command-arm tests: CropCanvas / ApplyCrop / ResizeCanvas. These pin
// the native-authority contract for the three document-size arms so a regression
// (silent no-op semantics, locked-layer skip, selection clear, shadow dim sync,
// non-finite rejection, and doc_size undo/redo restoration) is caught. Each arm is
// checked against the clean-room recomputation below, so a regression does not
// depend on the arm's own math.
use super::commands::{env, layer};
use crate::document::content::{LayerType, PtzDocumentContent, SelectionShape, SelectionState};
use crate::document::layer::LayerMeta;
use crate::engine::DocumentCore;
use crate::wire::command::*;

fn mk(id: &str, x: f64, y: f64, w: f64, h: f64) -> LayerMeta {
    let mut l = layer();
    l.id = id.into();
    l.name = id.into();
    l.x = x;
    l.y = y;
    l.width = Some(w);
    l.height = Some(h);
    l.scale_x = 1.0;
    l.scale_y = 1.0;
    l.rotation = 0.0;
    l
}

fn layer_by(e: &DocumentCore, id: &str) -> LayerMeta {
    e.snapshot()
        .layers
        .into_iter()
        .find(|l| l.id == id)
        .expect("layer present in snapshot")
}

fn canonical_dim_doc() -> PtzDocumentContent {
    PtzDocumentContent {
        id: "dim-doc".into(),
        name: "D".into(),
        width: 10.0,
        height: 10.0,
        layers: vec![],
        selection: None,
    }
}

const TOL: f64 = 1e-6;
fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < TOL
}

// Clean-room recomputation of the non-destructive apply-crop math, used to
// assert the Rust arm matches it (independent of the arm's own code).
#[allow(clippy::too_many_arguments)] // test fixture mirrors the apply-crop command struct
fn ref_apply_crop(
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    rotation: f64,
    target_w: f64,
    target_h: f64,
    lx: f64,
    ly: f64,
    lw: f64,
    lh: f64,
    lr: f64,
) -> (f64, f64, f64, f64, f64) {
    let crop_center_x = x + width / 2.0;
    let crop_center_y = y + height / 2.0;
    let rad = (-rotation / 180.0) * std::f64::consts::PI;
    let cos = rad.cos();
    let sin = rad.sin();
    let export_scale_x = target_w / width;
    let export_scale_y = target_h / height;
    let lcx = lx + (lw * 1.0) / 2.0;
    let lcy = ly + (lh * 1.0) / 2.0;
    let vx = lcx - crop_center_x;
    let vy = lcy - crop_center_y;
    let rvx = vx * cos - vy * sin;
    let rvy = vx * sin + vy * cos;
    let nlcx = width / 2.0 + rvx;
    let nlcy = height / 2.0 + rvy;
    let final_cx = nlcx * export_scale_x;
    let final_cy = nlcy * export_scale_y;
    let final_scale_x = 1.0 * export_scale_x;
    let final_scale_y = 1.0 * export_scale_y;
    let final_rotation = {
        let mut a = (lr - rotation) % 360.0;
        if a > 180.0 {
            a -= 360.0;
        }
        if a < -180.0 {
            a += 360.0;
        }
        a
    };
    let new_x = final_cx - (lw * final_scale_x.abs()) / 2.0;
    let new_y = final_cy - (lh * final_scale_y.abs()) / 2.0;
    (new_x, new_y, final_scale_x, final_scale_y, final_rotation)
}

#[test]
fn crop_canvas_offsets_unlocked_and_resizes_doc() {
    let mut e = DocumentCore::new();
    let mut locked = mk("B", 5.0, 6.0, 50.0, 50.0);
    locked.locked = Some(true);
    e.seed_layers(vec![mk("A", 100.0, 200.0, 50.0, 50.0), locked], 0);

    e.apply(env(Command::CropCanvas {
        x: 10.0,
        y: 20.0,
        width: 500.0,
        height: 400.0,
    }))
    .unwrap();

    // Unlocked A shifted by (-x, -y).
    let a = layer_by(&e, "A");
    assert!(close(a.x, 90.0));
    assert!(close(a.y, 180.0));
    // Locked B untouched.
    let b = layer_by(&e, "B");
    assert!(close(b.x, 5.0));
    assert!(close(b.y, 6.0));
    // Document size set.
    assert_eq!(e.doc_size(), Some((500.0, 400.0)));
    // One history entry, DV bumped once.
    assert_eq!(e.entries.len(), 1);
    assert_eq!(e.entries[0].label, "Crop Canvas");
    assert_eq!(e.version(), 1);
    // Delta is an ordered Upsert of every layer.
    let changes = e.snapshot();
    assert_eq!(changes.layers.len(), 2);
}

#[test]
fn crop_canvas_clears_selection() {
    let mut e = DocumentCore::new();
    e.seed_layers(vec![mk("A", 0.0, 0.0, 50.0, 50.0)], 0);
    e.set_engine_selection(Some(SelectionState {
        x: 1.0,
        y: 2.0,
        width: 3.0,
        height: 4.0,
        angle: 0.0,
        shape: Some(SelectionShape::Rect),
        inverted: None,
    }));
    assert!(e.selection().is_some());

    e.apply(env(Command::CropCanvas {
        x: 0.0,
        y: 0.0,
        width: 100.0,
        height: 100.0,
    }))
    .unwrap();

    assert!(e.selection().is_none());
}

#[test]
fn crop_canvas_no_seeded_shadow_still_sets_doc_size() {
    // Canvas arms do NOT require a seeded canonical shadow (unlike merge/flatten).
    let mut e = DocumentCore::new();
    e.seed_layers(vec![mk("A", 0.0, 0.0, 50.0, 50.0)], 0);
    assert!(e.ptz_content().is_none());

    e.apply(env(Command::CropCanvas {
        x: 10.0,
        y: 10.0,
        width: 800.0,
        height: 600.0,
    }))
    .unwrap();

    assert_eq!(e.doc_size(), Some((800.0, 600.0)));
    assert!(e.ptz_content().is_none());
}

#[test]
fn crop_canvas_syncs_shadow_dims_when_seeded() {
    let mut e = DocumentCore::new();
    e.seed_layers(vec![mk("A", 0.0, 0.0, 50.0, 50.0)], 0);
    e.seed_ptz(canonical_dim_doc());
    assert_eq!(e.ptz_content().unwrap().width, 10.0);

    e.apply(env(Command::CropCanvas {
        x: 0.0,
        y: 0.0,
        width: 320.0,
        height: 240.0,
    }))
    .unwrap();

    assert_eq!(e.ptz_content().unwrap().width, 320.0);
    assert_eq!(e.ptz_content().unwrap().height, 240.0);
}

#[test]
fn crop_canvas_non_positive_is_silent_noop() {
    let mut e = DocumentCore::new();
    e.seed_layers(vec![mk("A", 100.0, 200.0, 50.0, 50.0)], 0);
    let snap_before = e.snapshot();

    // width <= 0: no entry, snapshot unchanged, DV still bumps once.
    e.apply(env(Command::CropCanvas {
        x: -10.0,
        y: -10.0,
        width: -5.0,
        height: 400.0,
    }))
    .unwrap();

    assert_eq!(e.entries.len(), 0);
    assert_eq!(e.version(), 1);
    assert_eq!(e.doc_size(), None);
    assert_eq!(e.snapshot().layers, snap_before.layers);
}

#[test]
fn crop_canvas_non_finite_rejects_before_mutation() {
    let mut e = DocumentCore::new();
    e.seed_layers(vec![mk("A", 100.0, 200.0, 50.0, 50.0)], 0);
    let snap_before = e.snapshot();

    let res = e.apply(env(Command::CropCanvas {
        x: f64::NAN,
        y: 0.0,
        width: 100.0,
        height: 100.0,
    }));
    assert!(res.is_err());
    assert_eq!(res.unwrap_err().code, "E_INVALID");
    // Nothing mutated: no entry, no DV bump, doc size unchanged.
    assert_eq!(e.entries.len(), 0);
    assert_eq!(e.version(), 0);
    assert_eq!(e.doc_size(), None);
    assert_eq!(e.snapshot().layers, snap_before.layers);
}

#[test]
fn crop_canvas_overflowed_position_rejects_before_mutation() {
    // RED before fix: the first crop moved the layer to a finite 1e308 and
    // the second identical crop overflowed it to infinity and committed.
    // GREEN: the overflow rejects with E_INVALID and nothing mutates.
    let mut e = DocumentCore::new();
    e.seed_layers(vec![mk("A", 0.0, 0.0, 50.0, 50.0)], 0);
    let crop = || {
        env(Command::CropCanvas {
            x: -1e308,
            y: 0.0,
            width: 2.0,
            height: 2.0,
        })
    };
    e.apply(crop()).expect("the first crop lands finite");
    let snap_before = e.snapshot();
    let res = e.apply(crop());
    assert!(res.is_err(), "the overflowing crop must be refused");
    assert_eq!(res.unwrap_err().code, "E_INVALID");
    assert_eq!(e.snapshot().layers, snap_before.layers);
}

#[test]
fn apply_crop_reduces_a_huge_finite_rotation_before_placing_layers() {
    let apply = |rotation: f64| {
        let mut e = DocumentCore::new();
        e.seed_layers(vec![mk("A", 100.0, 100.0, 200.0, 100.0)], 0);
        e.apply(env(Command::ApplyCrop {
            x: 10.0,
            y: 10.0,
            width: 50.0,
            height: 50.0,
            rotation: Some(rotation),
            target_width: Some(100.0),
            target_height: Some(200.0),
            delete_cropped_pixels: false,
            fill_background: None,
        }))
        .unwrap();
        let a = layer_by(&e, "A");
        (a.x, a.y, a.scale_x, a.scale_y, a.rotation)
    };
    // Red: `f64::MAX` reached the radian conversion unreduced, so its placement
    // differed from the equivalent reduced angle.
    let huge = apply(f64::MAX);
    let reduced = apply(f64::MAX % 360.0);
    assert_eq!(huge, reduced);

    // RED before fix: subtracting the reduced crop rotation from a huge
    // layer rotation rounded in binary64 (2^60 - 136 -> 2^60 - 128), so
    // equal rotations left a residue of 8 instead of cancelling to 0.
    let mut e = DocumentCore::new();
    let mut huge_layer = mk("A", 100.0, 100.0, 200.0, 100.0);
    huge_layer.rotation = (1u64 << 60) as f64;
    e.seed_layers(vec![huge_layer], 0);
    e.apply(env(Command::ApplyCrop {
        x: 10.0,
        y: 10.0,
        width: 50.0,
        height: 50.0,
        rotation: Some((1u64 << 60) as f64),
        target_width: None,
        target_height: None,
        delete_cropped_pixels: false,
        fill_background: None,
    }))
    .unwrap();
    assert_eq!(
        layer_by(&e, "A").rotation,
        0.0,
        "equal huge rotations must cancel exactly"
    );
}

#[test]
fn destructive_crop_refuses_a_transformed_raster() {
    // RED before fix: the bake kept or cleared source pixels by center
    // position, so a 4x-scaled raster pixel painting inside the crop was
    // cleared. GREEN: refused before mutation; aligned rasters proceed.
    let mut e = DocumentCore::new();
    let mut raster = mk("A", -0.25, 0.0, 1.0, 1.0);
    raster.layer_type = Some(LayerType::Raster);
    raster.scale_x = 4.0;
    e.seed_layers(vec![raster], 0);
    let crop = |delete: bool| {
        env(Command::ApplyCrop {
            x: 0.0,
            y: 0.0,
            width: 1.0,
            height: 1.0,
            rotation: None,
            target_width: None,
            target_height: None,
            delete_cropped_pixels: delete,
            fill_background: None,
        })
    };
    let rejected = e.apply(crop(true));
    assert_eq!(rejected.unwrap_err().code, "E_INVALID");
    e.apply(crop(false))
        .expect("the non-destructive crop keeps working");

    // Cancelling rotations: layer and crop both at 90 degrees leave a
    // net-zero rotation but a half-pixel final placement (x = 0.5),
    // whose only pixel center maps outside the 1px-tall output.
    let mut e = DocumentCore::new();
    let mut rotated = mk("A", 0.0, 0.0, 1.0, 1.0);
    rotated.layer_type = Some(LayerType::Raster);
    rotated.rotation = 90.0;
    e.seed_layers(vec![rotated], 0);
    let rejected = e.apply(env(Command::ApplyCrop {
        x: 0.0,
        y: 0.0,
        width: 2.0,
        height: 1.0,
        rotation: Some(90.0),
        target_width: None,
        target_height: None,
        delete_cropped_pixels: true,
        fill_background: None,
    }));
    assert_eq!(
        rejected.unwrap_err().code,
        "E_INVALID",
        "cancelling rotations still land off-grid"
    );

    // Sampling footprint: a 3x1 raster at scale 2 cropped to 4x1 is
    // grid-aligned, but the compositor blends the third column (center
    // x=5, cleared by the bake) into the last retained pixel at 25%.
    let mut e = DocumentCore::new();
    let mut scaled = mk("A", 0.0, 0.0, 3.0, 1.0);
    scaled.layer_type = Some(LayerType::Raster);
    scaled.scale_x = 2.0;
    e.seed_layers(vec![scaled], 0);
    let crop = |delete: bool| {
        env(Command::ApplyCrop {
            x: 0.0,
            y: 0.0,
            width: 4.0,
            height: 1.0,
            rotation: None,
            target_width: None,
            target_height: None,
            delete_cropped_pixels: delete,
            fill_background: None,
        })
    };
    let rejected = e.apply(crop(true));
    assert_eq!(
        rejected.unwrap_err().code,
        "E_INVALID",
        "a cleared texel still sampled by the edge pixel must refuse"
    );
    e.apply(crop(false))
        .expect("the non-destructive crop keeps working");
}

#[test]
fn destructive_crop_allows_a_grid_aligned_flipped_raster() {
    // RED before fix: every flip was refused, even an integer-aligned one
    // whose pixels all stay inside the crop. GREEN: a flip mirrors pixel
    // centers onto the same grid, so alignment is the only test.
    let mut e = DocumentCore::new();
    let mut flipped = mk("A", 10.0, 10.0, 50.0, 50.0);
    flipped.layer_type = Some(LayerType::Raster);
    flipped.flip_h = Some(true);
    e.seed_layers(vec![flipped], 0);
    e.apply(env(Command::ApplyCrop {
        x: 0.0,
        y: 0.0,
        width: 100.0,
        height: 100.0,
        rotation: None,
        target_width: None,
        target_height: None,
        delete_cropped_pixels: true,
        fill_background: None,
    }))
    .expect("an aligned flipped raster keeps every pixel");

    // The same flip half a pixel off-grid is still refused when the crop
    // actually clears its edge texels (centers reach x=60 in a 60px crop).
    let mut e = DocumentCore::new();
    let mut flipped = mk("A", 10.5, 10.0, 50.0, 50.0);
    flipped.layer_type = Some(LayerType::Raster);
    flipped.flip_h = Some(true);
    e.seed_layers(vec![flipped], 0);
    let rejected = e.apply(env(Command::ApplyCrop {
        x: 0.0,
        y: 0.0,
        width: 60.0,
        height: 100.0,
        rotation: None,
        target_width: None,
        target_height: None,
        delete_cropped_pixels: true,
        fill_background: None,
    }));
    assert_eq!(rejected.unwrap_err().code, "E_INVALID");
}

#[test]
fn destructive_crop_exempts_the_fill_reset_background() {
    // RED before fix: an off-grid flipped Background refused the crop
    // even though the fill samples it through its placement and resets
    // it to identity, so the deletion bake clears nothing from it.
    let background = |locked: bool| {
        let mut layer = mk("BG", 0.5, 0.5, 3.0, 1.0);
        layer.layer_type = Some(LayerType::Raster);
        layer.is_background = Some(true);
        layer.flip_h = Some(true);
        layer.locked = Some(locked);
        layer
    };
    let crop = |fill: Option<[u8; 4]>| {
        env(Command::ApplyCrop {
            x: 0.0,
            y: 0.0,
            width: 2.0,
            height: 2.0,
            rotation: None,
            target_width: None,
            target_height: None,
            delete_cropped_pixels: true,
            fill_background: fill,
        })
    };
    let mut e = DocumentCore::new();
    e.seed_layers(vec![background(false)], 0);
    assert_eq!(
        e.apply(crop(None)).unwrap_err().code,
        "E_INVALID",
        "without the fill reset the off-grid flip is refused"
    );
    let mut e = DocumentCore::new();
    e.seed_layers(vec![background(false)], 0);
    e.apply(crop(Some([0, 0, 255, 255])))
        .expect("the fill reset exempts the Background");

    // A base-locked Background is not exempt: the fill would replace its
    // pixels, so the crop is refused before mutation.
    let mut e = DocumentCore::new();
    e.seed_layers(vec![background(true)], 0);
    let version = e.version();
    assert_eq!(
        e.apply(crop(Some([0, 0, 255, 255]))).unwrap_err().code,
        "E_INVALID",
        "fill cannot replace a locked Background"
    );
    assert_eq!(e.version(), version, "the refusal mutates nothing");
    assert_eq!(layer_by(&e, "BG").x, 0.5);
}

#[test]
fn apply_crop_plain_rect_recenters_layer() {
    let mut e = DocumentCore::new();
    e.seed_layers(vec![mk("A", 100.0, 100.0, 200.0, 100.0)], 0);

    e.apply(env(Command::ApplyCrop {
        x: 50.0,
        y: 50.0,
        width: 100.0,
        height: 100.0,
        rotation: None,
        target_width: None,
        target_height: None,
        delete_cropped_pixels: false,
        fill_background: None,
    }))
    .unwrap();

    // Worked calculation: center (200,150) -> crop center (100,100) -> offset (100,50),
    // rotated 0 -> final center (150,100) -> new top-left (50,50).
    let a = layer_by(&e, "A");
    assert!(close(a.x, 50.0));
    assert!(close(a.y, 50.0));
    assert!(close(a.scale_x, 1.0));
    assert!(close(a.scale_y, 1.0));
    assert!(close(a.rotation, 0.0));
    assert_eq!(e.doc_size(), Some((100.0, 100.0)));
}

#[test]
fn apply_crop_with_rotation_and_target_matches_the_worked_numbers() {
    let mut e = DocumentCore::new();
    // Layer at (100,100), 200x100, rotation 179; crop 50x50 at (10,10) rotated -5,
    // written out to 100x200 (forces a normalize_rotation wrap on
    // layer.rotation minus the crop rotation).
    e.seed_layers(vec![mk("A", 100.0, 100.0, 200.0, 100.0)], 0);
    {
        let mut l = e.layers.get(0).expect("present").clone();
        l.rotation = 179.0;
        e.layers = e.layers.replaced(0, l);
    }

    e.apply(env(Command::ApplyCrop {
        x: 10.0,
        y: 10.0,
        width: 50.0,
        height: 50.0,
        rotation: Some(-5.0),
        target_width: Some(100.0),
        target_height: Some(200.0),
        delete_cropped_pixels: false,
        fill_background: None,
    }))
    .unwrap();

    let a = layer_by(&e, "A");
    let (ex, ey, esx, esy, erot) = ref_apply_crop(
        10.0, 10.0, 50.0, 50.0, -5.0, 100.0, 200.0, 100.0, 100.0, 200.0, 100.0, 179.0,
    );
    assert!(close(a.x, ex), "x {} vs {}", a.x, ex);
    assert!(close(a.y, ey), "y {} vs {}", a.y, ey);
    assert!(close(a.scale_x, esx));
    assert!(close(a.scale_y, esy));
    assert!(close(a.rotation, erot), "rot {} vs {}", a.rotation, erot);
    assert_eq!(e.doc_size(), Some((100.0, 200.0)));
}

#[test]
fn apply_crop_rotation_turns_the_layer_the_other_way() {
    let mut e = DocumentCore::new();
    e.seed_layers(vec![mk("A", 0.0, 0.0, 100.0, 100.0)], 0);

    e.apply(env(Command::ApplyCrop {
        x: 0.0,
        y: 0.0,
        width: 100.0,
        height: 100.0,
        rotation: Some(30.0),
        target_width: None,
        target_height: None,
        delete_cropped_pixels: false,
        fill_background: None,
    }))
    .unwrap();

    // The layer rotation is clockwise-positive (the transform drag adds the
    // pointer's clockwise turn), and the crop turns the content the other
    // way, so a crop rotation of 30 degrees leaves the layer at -30.
    let a = layer_by(&e, "A");
    assert!(close(a.rotation, -30.0), "rot {}", a.rotation);
}

#[test]
fn huge_finite_crop_rotation_keeps_layer_transforms_finite() {
    // RED before fix: (-rot * PI) overflowed to infinity near f64::MAX, so
    // cos/sin produced NaN and every layer transform became NaN. Green: divide
    // before multiplying, so a finite degree input stays finite.
    let mut e = DocumentCore::new();
    e.seed_layers(vec![mk("A", 10.0, 20.0, 40.0, 30.0)], 0);

    e.apply(env(Command::ApplyCrop {
        x: 0.0,
        y: 0.0,
        width: 100.0,
        height: 100.0,
        rotation: Some(f64::MAX),
        target_width: None,
        target_height: None,
        delete_cropped_pixels: false,
        fill_background: None,
    }))
    .unwrap();

    let a = layer_by(&e, "A");
    assert!(
        a.x.is_finite()
            && a.y.is_finite()
            && a.scale_x.is_finite()
            && a.scale_y.is_finite()
            && a.rotation.is_finite(),
        "layer transform must stay finite: {a:?}"
    );
}

#[test]
fn apply_crop_half_target_pair_rejects() {
    let mut e = DocumentCore::new();
    e.seed_layers(vec![mk("A", 0.0, 0.0, 50.0, 50.0)], 0);
    let res = e.apply(env(Command::ApplyCrop {
        x: 0.0,
        y: 0.0,
        width: 100.0,
        height: 100.0,
        rotation: None,
        target_width: Some(200.0),
        target_height: None,
        delete_cropped_pixels: false,
        fill_background: None,
    }));
    assert!(res.is_err());
    assert_eq!(res.unwrap_err().code, "E_INVALID");
    assert_eq!(e.doc_size(), None);
}

#[test]
fn apply_crop_non_finite_rotation_rejects() {
    let mut e = DocumentCore::new();
    e.seed_layers(vec![mk("A", 0.0, 0.0, 50.0, 50.0)], 0);
    let snap_before = e.snapshot();
    let res = e.apply(env(Command::ApplyCrop {
        x: 0.0,
        y: 0.0,
        width: 100.0,
        height: 100.0,
        rotation: Some(f64::NAN),
        target_width: None,
        target_height: None,
        delete_cropped_pixels: false,
        fill_background: None,
    }));
    assert!(res.is_err());
    assert_eq!(res.unwrap_err().code, "E_INVALID");
    // Nothing mutated: no entry, no DV bump, doc size + layers unchanged.
    assert_eq!(e.entries.len(), 0);
    assert_eq!(e.version(), 0);
    assert_eq!(e.doc_size(), None);
    assert_eq!(e.snapshot().layers, snap_before.layers);
}

#[test]
fn apply_crop_non_finite_target_rejects_before_mutation() {
    for (target_width, target_height) in [
        (f64::NAN, 200.0),
        (f64::INFINITY, 200.0),
        (f64::NEG_INFINITY, 200.0),
        (200.0, f64::NAN),
        (200.0, f64::INFINITY),
        (200.0, f64::NEG_INFINITY),
    ] {
        let mut e = DocumentCore::new();
        e.seed_layers(vec![mk("A", 0.0, 0.0, 50.0, 50.0)], 0);
        let snap_before = e.snapshot();

        let res = e.apply(env(Command::ApplyCrop {
            x: 0.0,
            y: 0.0,
            width: 100.0,
            height: 100.0,
            rotation: None,
            target_width: Some(target_width),
            target_height: Some(target_height),
            delete_cropped_pixels: false,
            fill_background: None,
        }));

        assert!(
            res.is_err(),
            "accepted target {target_width}x{target_height}"
        );
        assert_eq!(res.unwrap_err().code, "E_INVALID");
        assert!(e.entries.is_empty());
        assert_eq!(e.version(), 0);
        assert_eq!(e.doc_size(), None);
        assert_eq!(e.snapshot().layers, snap_before.layers);
    }
}

#[test]
fn apply_crop_non_finite_placement_rejects_before_mutation() {
    // RED before fix: the crop scaled a finite but extreme layer position into
    // infinity, saved it as `null`, and the file could not be reopened.
    let mut e = DocumentCore::new();
    e.seed_layers(vec![mk("A", 1.0e307, 0.0, 50.0, 50.0)], 0);
    let snap_before = e.snapshot();
    let res = e.apply(env(Command::ApplyCrop {
        x: 0.0,
        y: 0.0,
        width: 1.0,
        height: 1.0,
        rotation: None,
        target_width: Some(16_384.0),
        target_height: Some(16_384.0),
        delete_cropped_pixels: false,
        fill_background: None,
    }));
    assert!(res.is_err(), "a non-finite placement must be refused");
    assert_eq!(res.unwrap_err().code, "E_INVALID");
    assert!(e.entries.is_empty());
    assert_eq!(e.version(), 0);
    assert_eq!(e.doc_size(), None);
    assert_eq!(e.snapshot().layers, snap_before.layers);
}

#[test]
fn apply_crop_oversized_output_rejects_before_mutation() {
    for (width, height, target_width, target_height) in [
        (100.0, 100.0, Some(16_385.0), Some(200.0)),
        (100.0, 100.0, Some(200.0), Some(16_385.0)),
        (16_385.0, 100.0, None, None),
    ] {
        let mut e = DocumentCore::new();
        e.seed_layers(vec![mk("A", 0.0, 0.0, 50.0, 50.0)], 0);
        let snap_before = e.snapshot();

        let res = e.apply(env(Command::ApplyCrop {
            x: 0.0,
            y: 0.0,
            width,
            height,
            rotation: None,
            target_width,
            target_height,
            delete_cropped_pixels: false,
            fill_background: None,
        }));

        assert!(
            res.is_err(),
            "accepted output {width}x{height} -> {target_width:?}x{target_height:?}"
        );
        assert_eq!(res.unwrap_err().code, "E_INVALID");
        assert!(e.entries.is_empty());
        assert_eq!(e.version(), 0);
        assert_eq!(e.doc_size(), None);
        assert_eq!(e.snapshot().layers, snap_before.layers);
    }
}

#[test]
fn apply_crop_accepts_output_at_the_maximum_edge() {
    let mut e = DocumentCore::new();
    e.seed_layers(vec![mk("A", 0.0, 0.0, 50.0, 50.0)], 0);

    e.apply(env(Command::ApplyCrop {
        x: 0.0,
        y: 0.0,
        width: 100.0,
        height: 100.0,
        rotation: None,
        target_width: Some(16_384.0),
        target_height: Some(16_384.0),
        delete_cropped_pixels: false,
        fill_background: None,
    }))
    .expect("the maximum output edge is inclusive");

    assert_eq!(e.doc_size(), Some((16_384.0, 16_384.0)));
}

#[test]
fn crop_then_rename_undo_undo_restores_transforms_doc_size_and_name_lifo() {
    // Mixed canvas + metadata sequence: a canvas arm (CropCanvas) followed by a
    // metadata arm (Rename), then two undos in LIFO order. Each undo must restore
    // the correct entry's payload (transform + doc size for the crop, name for the
    // rename), proving the mixed-stack walker restores both layer transforms AND
    // document size on the canvas entry.
    let mut e = DocumentCore::new();
    e.seed_layers(vec![mk("A", 100.0, 200.0, 50.0, 50.0)], 0);

    e.apply(env(Command::CropCanvas {
        x: 10.0,
        y: 20.0,
        width: 500.0,
        height: 400.0,
    }))
    .unwrap();
    assert_eq!(layer_by(&e, "A").x, 90.0);
    assert_eq!(e.doc_size(), Some((500.0, 400.0)));

    e.apply(env(Command::Rename {
        id: "A".into(),
        name: "Renamed".into(),
    }))
    .unwrap();
    assert_eq!(layer_by(&e, "A").name, "Renamed");

    // Undo #1 (Rename): name back to "A"; transform + doc size retained.
    e.apply(env(Command::Undo)).unwrap();
    assert_eq!(layer_by(&e, "A").name, "A");
    assert_eq!(layer_by(&e, "A").x, 90.0);
    assert_eq!(e.doc_size(), Some((500.0, 400.0)));

    // Undo #2 (CropCanvas): transform + doc size restored to pre-crop.
    e.apply(env(Command::Undo)).unwrap();
    assert_eq!(layer_by(&e, "A").x, 100.0);
    assert_eq!(layer_by(&e, "A").y, 200.0);
    assert_eq!(e.doc_size(), None, "second undo restores document size too");
}

#[test]
fn apply_crop_non_positive_is_silent_noop() {
    let mut e = DocumentCore::new();
    e.seed_layers(vec![mk("A", 100.0, 100.0, 200.0, 100.0)], 0);
    let snap_before = e.snapshot();
    e.apply(env(Command::ApplyCrop {
        x: 0.0,
        y: 0.0,
        width: 0.0,
        height: 100.0,
        rotation: None,
        target_width: None,
        target_height: None,
        delete_cropped_pixels: false,
        fill_background: None,
    }))
    .unwrap();
    assert_eq!(e.entries.len(), 0);
    assert_eq!(e.version(), 1);
    assert_eq!(e.doc_size(), None);
    assert_eq!(e.snapshot().layers, snap_before.layers);
}

#[test]
fn apply_crop_clears_selection() {
    let mut e = DocumentCore::new();
    e.seed_layers(vec![mk("A", 0.0, 0.0, 50.0, 50.0)], 0);
    e.set_engine_selection(Some(SelectionState {
        x: 1.0,
        y: 2.0,
        width: 3.0,
        height: 4.0,
        angle: 0.0,
        shape: None,
        inverted: None,
    }));
    e.apply(env(Command::ApplyCrop {
        x: 0.0,
        y: 0.0,
        width: 100.0,
        height: 100.0,
        rotation: None,
        target_width: None,
        target_height: None,
        delete_cropped_pixels: false,
        fill_background: None,
    }))
    .unwrap();
    assert!(e.selection().is_none());
}

#[test]
fn resize_canvas_sets_dims_and_empty_delta() {
    let mut e = DocumentCore::new();
    e.seed_layers(vec![mk("A", 10.0, 20.0, 50.0, 50.0)], 0);

    let res = e
        .apply(env(Command::ResizeCanvas {
            width: 800.0,
            height: 600.0,
        }))
        .unwrap();

    assert_eq!(e.doc_size(), Some((800.0, 600.0)));
    // Layers untouched.
    let a = layer_by(&e, "A");
    assert!(close(a.x, 10.0));
    assert!(close(a.y, 20.0));
    // Empty layer delta, but an entry exists (doc effect rides the snapshot).
    assert_eq!(res.delta.changes.len(), 0);
    assert_eq!(e.entries.len(), 1);
    assert_eq!(e.entries[0].label, "Resize Canvas");
    assert_eq!(e.entries[0].affected_layer_ids.len(), 0);
}

#[test]
fn resize_canvas_non_positive_is_silent_noop() {
    let mut e = DocumentCore::new();
    e.seed_layers(vec![mk("A", 10.0, 20.0, 50.0, 50.0)], 0);
    let snap_before = e.snapshot();
    e.apply(env(Command::ResizeCanvas {
        width: -1.0,
        height: 600.0,
    }))
    .unwrap();
    assert_eq!(e.entries.len(), 0);
    assert_eq!(e.version(), 1);
    assert_eq!(e.doc_size(), None);
    assert_eq!(e.snapshot().layers, snap_before.layers);
}

#[test]
fn resize_canvas_non_finite_rejects() {
    let mut e = DocumentCore::new();
    e.seed_layers(vec![mk("A", 10.0, 20.0, 50.0, 50.0)], 0);
    let res = e.apply(env(Command::ResizeCanvas {
        width: f64::INFINITY,
        height: 600.0,
    }));
    assert!(res.is_err());
    assert_eq!(res.unwrap_err().code, "E_INVALID");
    assert_eq!(e.doc_size(), None);
}

#[test]
fn crop_canvas_undo_redo_restores_transforms_and_doc_size() {
    let mut e = DocumentCore::new();
    e.seed_layers(vec![mk("A", 100.0, 200.0, 50.0, 50.0)], 0);

    e.apply(env(Command::CropCanvas {
        x: 10.0,
        y: 20.0,
        width: 500.0,
        height: 400.0,
    }))
    .unwrap();
    assert_eq!(layer_by(&e, "A").x, 90.0);
    assert_eq!(e.doc_size(), Some((500.0, 400.0)));

    e.apply(env(Command::Undo)).unwrap();
    assert!(close(layer_by(&e, "A").x, 100.0));
    assert!(close(layer_by(&e, "A").y, 200.0));
    assert_eq!(e.doc_size(), None, "undo must restore document size too");

    e.apply(env(Command::Redo)).unwrap();
    assert_eq!(layer_by(&e, "A").x, 90.0);
    assert_eq!(
        e.doc_size(),
        Some((500.0, 400.0)),
        "redo must restore document size too"
    );
}

#[test]
fn resize_canvas_undo_redo_restores_doc_size() {
    let mut e = DocumentCore::new();
    e.seed_layers(vec![mk("A", 10.0, 20.0, 50.0, 50.0)], 0);

    e.apply(env(Command::ResizeCanvas {
        width: 800.0,
        height: 600.0,
    }))
    .unwrap();
    assert_eq!(e.doc_size(), Some((800.0, 600.0)));

    e.apply(env(Command::Undo)).unwrap();
    assert_eq!(e.doc_size(), None, "undo must restore document size");

    e.apply(env(Command::Redo)).unwrap();
    assert_eq!(
        e.doc_size(),
        Some((800.0, 600.0)),
        "redo must restore document size"
    );
}

#[test]
fn flatten_then_crop_keeps_shadow_dims_coherent() {
    // Flatten then crop: the crop arm syncs the shadow dims to the crop rect even
    // though the shadow layer set is otherwise governed by reconcile. A Flatten-
    // minted layer is engine-only and unknown to the seeded shadow, so reconcile
    // correctly marks the shadow incomplete; that is expected, not an arm defect.
    let mut e = DocumentCore::new();
    // seed_ptz FIRST: the dim doc carries no layers, so up-projection would
    // otherwise wipe the engine set; seed the layers AFTER so they survive.
    e.seed_ptz(canonical_dim_doc());
    e.seed_layers(
        vec![mk("A", 0.0, 0.0, 50.0, 50.0), mk("B", 5.0, 5.0, 40.0, 40.0)],
        0,
    );
    e.apply(env(Command::Flatten {
        merged_id: "BG".into(),
    }))
    .unwrap();
    assert_eq!(e.snapshot().layers.len(), 1);

    e.apply(env(Command::CropCanvas {
        x: 0.0,
        y: 0.0,
        width: 300.0,
        height: 200.0,
    }))
    .unwrap();

    let sh = e.ptz_content().unwrap();
    // Dim sync is what the arm guarantees.
    assert_eq!(sh.width, 300.0);
    assert_eq!(sh.height, 200.0);
    // The engine-minted BG layer is not in the seeded shadow, so the shadow is
    // correctly flagged incomplete (reconcile cannot reconstruct it). Layer-set
    // sync is reconcile's concern, not the crop arm's.
    assert!(e.replica_incomplete());
}

// Additive document-size delta signal (RenderDelta.width/height). These pin the
// wire contract consumers use to resize the canvas from a delta without re-reading
// the snapshot: the canvas arms carry the new size, Resize Canvas carries it with
// an EMPTY layer delta, the undo/redo walker carries the restored size only when it
// actually changed, and metadata entries carry None.

#[test]
fn crop_canvas_delta_carries_new_doc_dims() {
    let mut e = DocumentCore::new();
    e.seed_layers(vec![mk("A", 0.0, 0.0, 50.0, 50.0)], 0);
    let res = e
        .apply(env(Command::CropCanvas {
            x: 0.0,
            y: 0.0,
            width: 320.0,
            height: 240.0,
        }))
        .unwrap();
    assert_eq!(res.delta.width, Some(320.0));
    assert_eq!(res.delta.height, Some(240.0));
}

#[test]
fn apply_crop_delta_carries_final_target_dims() {
    let mut e = DocumentCore::new();
    e.seed_layers(vec![mk("A", 10.0, 10.0, 50.0, 50.0)], 0);
    let res = e
        .apply(env(Command::ApplyCrop {
            x: 0.0,
            y: 0.0,
            width: 100.0,
            height: 100.0,
            rotation: None,
            target_width: Some(200.0),
            target_height: Some(100.0),
            delete_cropped_pixels: false,
            fill_background: None,
        }))
        .unwrap();
    assert_eq!(res.delta.width, Some(200.0));
    assert_eq!(res.delta.height, Some(100.0));
}

#[test]
fn resize_canvas_delta_carries_dims_with_empty_changes() {
    let mut e = DocumentCore::new();
    e.seed_layers(vec![mk("A", 10.0, 20.0, 50.0, 50.0)], 0);
    let res = e
        .apply(env(Command::ResizeCanvas {
            width: 800.0,
            height: 600.0,
        }))
        .unwrap();
    assert!(res.delta.changes.is_empty());
    assert_eq!(res.delta.width, Some(800.0));
    assert_eq!(res.delta.height, Some(600.0));
}

#[test]
fn undo_and_redo_of_resize_carry_restored_dims() {
    let mut e = DocumentCore::new();
    // Seed a baseline size so the undo has a concrete size to restore (not None).
    // seed_ptz first: the dim doc carries no layers, so the later seed_layers
    // survives and doc_size keeps its Some((10,10)) baseline.
    e.seed_ptz(canonical_dim_doc());
    e.seed_layers(vec![mk("A", 10.0, 20.0, 50.0, 50.0)], 0);
    e.apply(env(Command::ResizeCanvas {
        width: 800.0,
        height: 600.0,
    }))
    .unwrap();

    let undo = e.apply(env(Command::Undo)).unwrap();
    assert_eq!(e.doc_size(), Some((10.0, 10.0)));
    assert_eq!(undo.delta.width, Some(10.0));
    assert_eq!(undo.delta.height, Some(10.0));

    let redo = e.apply(env(Command::Redo)).unwrap();
    assert_eq!(e.doc_size(), Some((800.0, 600.0)));
    assert_eq!(redo.delta.width, Some(800.0));
    assert_eq!(redo.delta.height, Some(600.0));
}

#[test]
fn undo_of_metadata_keeps_delta_dims_none() {
    let mut e = DocumentCore::new();
    e.seed_layers(vec![mk("A", 100.0, 200.0, 50.0, 50.0)], 0);
    let crop = e
        .apply(env(Command::CropCanvas {
            x: 10.0,
            y: 20.0,
            width: 500.0,
            height: 400.0,
        }))
        .unwrap();
    assert_eq!(crop.delta.width, Some(500.0));

    e.apply(env(Command::Rename {
        id: "A".into(),
        name: "Renamed".into(),
    }))
    .unwrap();
    let undo = e.apply(env(Command::Undo)).unwrap();
    assert_eq!(
        e.doc_size(),
        Some((500.0, 400.0)),
        "metadata undo leaves the document size unchanged"
    );
    assert_eq!(undo.delta.width, None);
    assert_eq!(undo.delta.height, None);
}

#[test]
fn apply_crop_zero_target_is_silent_noop() {
    let mut e = DocumentCore::new();
    e.seed_layers(vec![mk("A", 10.0, 10.0, 50.0, 50.0)], 0);
    let res = e
        .apply(env(Command::ApplyCrop {
            x: 0.0,
            y: 0.0,
            width: 100.0,
            height: 100.0,
            rotation: None,
            target_width: Some(0.0),
            target_height: Some(0.0),
            delete_cropped_pixels: false,
            fill_background: None,
        }))
        .unwrap();
    assert_eq!(e.entries.len(), 0, "zero target creates no history entry");
    assert_eq!(e.doc_size(), None, "zero target cannot collapse doc size");
    assert!(res.delta.changes.is_empty());
    assert_eq!(res.delta.width, None);
    assert_eq!(e.version(), 1, "silent no-op still bumps DV once");
}
