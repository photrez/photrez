// Canvas-size command-arm tests: CropCanvas / ApplyCrop / ResizeCanvas. These pin
// the native-authority contract for the three document-size arms so a regression
// (silent no-op semantics, locked-layer skip, selection clear, shadow dim sync,
// non-finite rejection, and doc_size undo/redo restoration) is caught. Each arm is
// checked against the clean-room recomputation below, so a regression does not
// depend on the arm's own math.
use super::SeedTestLayers;
use super::commands::{env, layer};
use crate::document::content::{
    LayerType, PtzDocumentContent, PtzLayer, SelectionShape, SelectionState,
};
use crate::engine::DocumentCore;
use crate::wire::command::*;

fn mk(id: &str, x: f64, y: f64, w: f64, h: f64) -> PtzLayer {
    let mut l = layer();
    l.id = id.into();
    l.name = id.into();
    l.transform.x = x;
    l.transform.y = y;
    l.width = w;
    l.height = h;
    l.transform.scale_x = 1.0;
    l.transform.scale_y = 1.0;
    l.transform.rotation = 0.0;
    l
}

fn layer_by(e: &DocumentCore, id: &str) -> PtzLayer {
    e.view()
        .layers
        .iter()
        .find(|l| l.id == id)
        .map(|l| l.as_ref().clone())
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

fn sized_doc(width: f64, height: f64) -> PtzDocumentContent {
    PtzDocumentContent {
        width,
        height,
        ..canonical_dim_doc()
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
    locked.locked = true;
    e.seed_test_layers(vec![mk("A", 100.0, 200.0, 50.0, 50.0), locked], 0);

    e.apply(env(Command::CropCanvas {
        x: 10.0,
        y: 20.0,
        width: 500.0,
        height: 400.0,
    }))
    .unwrap();

    // Unlocked A shifted by (-x, -y).
    let a = layer_by(&e, "A");
    assert!(close(a.transform.x, 90.0));
    assert!(close(a.transform.y, 180.0));
    // Locked B untouched.
    let b = layer_by(&e, "B");
    assert!(close(b.transform.x, 5.0));
    assert!(close(b.transform.y, 6.0));
    // Document size set.
    assert_eq!(e.doc_size(), Some((500.0, 400.0)));
    // One history entry, DV bumped once.
    assert_eq!(e.entries.len(), 1);
    assert_eq!(e.entries[0].label, "Crop Canvas");
    assert_eq!(e.version(), 1);
    // The view carries every layer.
    let changes = e.view();
    assert_eq!(changes.layers.len(), 2);
}

#[test]
fn crop_canvas_clears_selection() {
    let mut e = DocumentCore::new();
    e.seed_test_layers(vec![mk("A", 0.0, 0.0, 50.0, 50.0)], 0);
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
fn crop_canvas_without_seeded_doc_still_sets_doc_size() {
    // Canvas arms do NOT require a seeded document (unlike merge/flatten).
    let mut e = DocumentCore::new();
    e.seed_test_layers(vec![mk("A", 0.0, 0.0, 50.0, 50.0)], 0);
    assert!(e.doc_size().is_none());

    e.apply(env(Command::CropCanvas {
        x: 10.0,
        y: 10.0,
        width: 800.0,
        height: 600.0,
    }))
    .unwrap();

    assert_eq!(e.doc_size(), Some((800.0, 600.0)));
    assert_eq!(e.view().layers.len(), 1);
}

#[test]
fn crop_canvas_syncs_doc_dims_when_seeded() {
    let mut e = DocumentCore::new();
    e.seed_test_layers(vec![mk("A", 0.0, 0.0, 50.0, 50.0)], 0);
    e.seed_ptz(canonical_dim_doc());
    assert_eq!(e.doc_size(), Some((10.0, 10.0)));

    e.apply(env(Command::CropCanvas {
        x: 0.0,
        y: 0.0,
        width: 320.0,
        height: 240.0,
    }))
    .unwrap();

    assert_eq!(e.doc_size(), Some((320.0, 240.0)));
    assert_eq!((e.view().width, e.view().height), (320.0, 240.0));
}

#[test]
fn crop_canvas_non_positive_is_silent_noop() {
    let mut e = DocumentCore::new();
    e.seed_test_layers(vec![mk("A", 100.0, 200.0, 50.0, 50.0)], 0);
    let snap_before = e.layers().to_vec();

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
    assert_eq!(e.layers(), snap_before.as_slice());
}

#[test]
fn crop_canvas_non_finite_rejects_before_mutation() {
    let mut e = DocumentCore::new();
    e.seed_test_layers(vec![mk("A", 100.0, 200.0, 50.0, 50.0)], 0);
    let snap_before = e.layers().to_vec();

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
    assert_eq!(e.layers(), snap_before.as_slice());
}

#[test]
fn crop_canvas_overflowed_position_rejects_before_mutation() {
    // The first crop lands the layer at a finite position near 1e308. The
    // second identical crop would overflow it, so it rejects with E_INVALID
    // and the layers stay unchanged.
    let mut e = DocumentCore::new();
    e.seed_test_layers(vec![mk("A", 0.0, 0.0, 50.0, 50.0)], 0);
    let crop = || {
        env(Command::CropCanvas {
            x: -1e308,
            y: 0.0,
            width: 2.0,
            height: 2.0,
        })
    };
    e.apply(crop()).expect("the first crop lands finite");
    let snap_before = e.layers().to_vec();
    let res = e.apply(crop());
    assert!(res.is_err(), "the overflowing crop must be refused");
    assert_eq!(res.unwrap_err().code, "E_INVALID");
    assert_eq!(e.layers(), snap_before.as_slice());
}

#[test]
fn apply_crop_reduces_a_huge_finite_rotation_before_placing_layers() {
    let apply = |rotation: f64| {
        let mut e = DocumentCore::new();
        e.seed_test_layers(vec![mk("A", 100.0, 100.0, 200.0, 100.0)], 0);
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
        (
            a.transform.x,
            a.transform.y,
            a.transform.scale_x,
            a.transform.scale_y,
            a.transform.rotation,
        )
    };
    // A `f64::MAX` rotation places layers exactly like the equivalent reduced
    // angle, `f64::MAX % 360.0`.
    let huge = apply(f64::MAX);
    let reduced = apply(f64::MAX % 360.0);
    assert_eq!(huge, reduced);

    // Equal huge layer and crop rotations cancel exactly to 0, even though
    // binary64 rounds 2^60 - 136 to 2^60 - 128.
    let mut e = DocumentCore::new();
    let mut huge_layer = mk("A", 100.0, 100.0, 200.0, 100.0);
    huge_layer.transform.rotation = (1u64 << 60) as f64;
    e.seed_test_layers(vec![huge_layer], 0);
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
        layer_by(&e, "A").transform.rotation,
        0.0,
        "equal huge rotations must cancel exactly"
    );
}

#[test]
fn destructive_crop_refuses_a_transformed_raster() {
    // A 4x-scaled raster whose pixel paints inside the crop is refused with
    // E_INVALID before mutation. An aligned raster proceeds, and the
    // non-destructive crop keeps working.
    let mut e = DocumentCore::new();
    let mut raster = mk("A", -0.25, 0.0, 1.0, 1.0);
    raster.layer_type = LayerType::Raster;
    raster.transform.scale_x = 4.0;
    e.seed_test_layers(vec![raster], 0);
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
    rotated.layer_type = LayerType::Raster;
    rotated.transform.rotation = 90.0;
    e.seed_test_layers(vec![rotated], 0);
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
    scaled.layer_type = LayerType::Raster;
    scaled.transform.scale_x = 2.0;
    e.seed_test_layers(vec![scaled], 0);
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
    // A flip mirrors pixel centers onto the same grid, so alignment is the
    // only test: an integer-aligned flipped raster keeps every pixel.
    let mut e = DocumentCore::new();
    let mut flipped = mk("A", 10.0, 10.0, 50.0, 50.0);
    flipped.layer_type = LayerType::Raster;
    flipped.transform.flip_h = true;
    e.seed_test_layers(vec![flipped], 0);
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
    flipped.layer_type = LayerType::Raster;
    flipped.transform.flip_h = true;
    e.seed_test_layers(vec![flipped], 0);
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
    // An off-grid flipped Background does not refuse the crop. The fill
    // samples it through its placement and resets it to identity, so the
    // deletion bake clears nothing from it.
    let background = |locked: bool| {
        let mut layer = mk("BG", 0.5, 0.5, 3.0, 1.0);
        layer.layer_type = LayerType::Raster;
        layer.is_background = Some(true);
        layer.transform.flip_h = true;
        layer.locked = locked;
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
    e.seed_test_layers(vec![background(false)], 0);
    assert_eq!(
        e.apply(crop(None)).unwrap_err().code,
        "E_INVALID",
        "without the fill reset the off-grid flip is refused"
    );
    let mut e = DocumentCore::new();
    e.seed_test_layers(vec![background(false)], 0);
    e.apply(crop(Some([0, 0, 255, 255])))
        .expect("the fill reset exempts the Background");

    // A base-locked Background is not exempt: the fill would replace its
    // pixels, so the crop is refused before mutation.
    let mut e = DocumentCore::new();
    e.seed_test_layers(vec![background(true)], 0);
    let version = e.version();
    assert_eq!(
        e.apply(crop(Some([0, 0, 255, 255]))).unwrap_err().code,
        "E_INVALID",
        "fill cannot replace a locked Background"
    );
    assert_eq!(e.version(), version, "the refusal mutates nothing");
    assert_eq!(layer_by(&e, "BG").transform.x, 0.5);
}

#[test]
fn apply_crop_plain_rect_recenters_layer() {
    let mut e = DocumentCore::new();
    e.seed_test_layers(vec![mk("A", 100.0, 100.0, 200.0, 100.0)], 0);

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
    assert!(close(a.transform.x, 50.0));
    assert!(close(a.transform.y, 50.0));
    assert!(close(a.transform.scale_x, 1.0));
    assert!(close(a.transform.scale_y, 1.0));
    assert!(close(a.transform.rotation, 0.0));
    assert_eq!(e.doc_size(), Some((100.0, 100.0)));
}

#[test]
fn apply_crop_with_rotation_and_target_matches_the_worked_numbers() {
    let mut e = DocumentCore::new();
    // Layer at (100,100), 200x100, rotation 179; crop 50x50 at (10,10) rotated -5,
    // written out to 100x200 (forces a normalize_rotation wrap on
    // layer.rotation minus the crop rotation).
    e.seed_test_layers(vec![mk("A", 100.0, 100.0, 200.0, 100.0)], 0);
    {
        let mut l = e.layers.get(0).expect("present").clone();
        l.transform.rotation = 179.0;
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
    assert!(close(a.transform.x, ex), "x {} vs {}", a.transform.x, ex);
    assert!(close(a.transform.y, ey), "y {} vs {}", a.transform.y, ey);
    assert!(close(a.transform.scale_x, esx));
    assert!(close(a.transform.scale_y, esy));
    assert!(
        close(a.transform.rotation, erot),
        "rot {} vs {}",
        a.transform.rotation,
        erot
    );
    assert_eq!(e.doc_size(), Some((100.0, 200.0)));
}

#[test]
fn apply_crop_rotation_turns_the_layer_the_other_way() {
    let mut e = DocumentCore::new();
    e.seed_test_layers(vec![mk("A", 0.0, 0.0, 100.0, 100.0)], 0);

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
    assert!(
        close(a.transform.rotation, -30.0),
        "rot {}",
        a.transform.rotation
    );
}

#[test]
fn huge_finite_crop_rotation_keeps_layer_transforms_finite() {
    // A finite degree input (`f64::MAX`) keeps every layer transform finite.
    // The radians conversion divides before it multiplies, so it cannot
    // overflow to infinity and turn cos/sin into NaN.
    let mut e = DocumentCore::new();
    e.seed_test_layers(vec![mk("A", 10.0, 20.0, 40.0, 30.0)], 0);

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
        a.transform.x.is_finite()
            && a.transform.y.is_finite()
            && a.transform.scale_x.is_finite()
            && a.transform.scale_y.is_finite()
            && a.transform.rotation.is_finite(),
        "layer transform must stay finite: {a:?}"
    );
}

#[test]
fn apply_crop_half_target_pair_rejects() {
    let mut e = DocumentCore::new();
    e.seed_test_layers(vec![mk("A", 0.0, 0.0, 50.0, 50.0)], 0);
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
    e.seed_test_layers(vec![mk("A", 0.0, 0.0, 50.0, 50.0)], 0);
    let snap_before = e.layers().to_vec();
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
    assert_eq!(e.layers(), snap_before.as_slice());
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
        e.seed_test_layers(vec![mk("A", 0.0, 0.0, 50.0, 50.0)], 0);
        let snap_before = e.layers().to_vec();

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
        assert_eq!(e.layers(), snap_before.as_slice());
    }
}

#[test]
fn apply_crop_non_finite_placement_rejects_before_mutation() {
    // A crop that scales an extreme finite layer position (1.0e307) into
    // infinity rejects with E_INVALID before mutation. A non-finite coordinate
    // serializes as `null` and leaves the file unopenable.
    let mut e = DocumentCore::new();
    e.seed_test_layers(vec![mk("A", 1.0e307, 0.0, 50.0, 50.0)], 0);
    let snap_before = e.layers().to_vec();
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
    assert_eq!(e.layers(), snap_before.as_slice());
}

#[test]
fn apply_crop_oversized_output_rejects_before_mutation() {
    for (width, height, target_width, target_height) in [
        (100.0, 100.0, Some(16_385.0), Some(200.0)),
        (100.0, 100.0, Some(200.0), Some(16_385.0)),
        (16_385.0, 100.0, None, None),
    ] {
        let mut e = DocumentCore::new();
        e.seed_test_layers(vec![mk("A", 0.0, 0.0, 50.0, 50.0)], 0);
        let snap_before = e.layers().to_vec();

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
        assert_eq!(e.layers(), snap_before.as_slice());
    }
}

#[test]
fn apply_crop_accepts_output_at_the_maximum_edge() {
    let mut e = DocumentCore::new();
    e.seed_test_layers(vec![mk("A", 0.0, 0.0, 50.0, 50.0)], 0);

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
    e.seed_test_layers(vec![mk("A", 100.0, 200.0, 50.0, 50.0)], 0);

    e.apply(env(Command::CropCanvas {
        x: 10.0,
        y: 20.0,
        width: 500.0,
        height: 400.0,
    }))
    .unwrap();
    assert_eq!(layer_by(&e, "A").transform.x, 90.0);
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
    assert_eq!(layer_by(&e, "A").transform.x, 90.0);
    assert_eq!(e.doc_size(), Some((500.0, 400.0)));

    // Undo #2 (CropCanvas): transform + doc size restored to pre-crop.
    e.apply(env(Command::Undo)).unwrap();
    assert_eq!(layer_by(&e, "A").transform.x, 100.0);
    assert_eq!(layer_by(&e, "A").transform.y, 200.0);
    assert_eq!(e.doc_size(), None, "second undo restores document size too");
}

#[test]
fn apply_crop_non_positive_is_silent_noop() {
    let mut e = DocumentCore::new();
    e.seed_test_layers(vec![mk("A", 100.0, 100.0, 200.0, 100.0)], 0);
    let snap_before = e.layers().to_vec();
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
    assert_eq!(e.layers(), snap_before.as_slice());
}

#[test]
fn apply_crop_clears_selection() {
    let mut e = DocumentCore::new();
    e.seed_test_layers(vec![mk("A", 0.0, 0.0, 50.0, 50.0)], 0);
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
fn resize_canvas_sets_dims_and_keeps_layers() {
    let mut e = DocumentCore::new();
    e.seed_test_layers(vec![mk("A", 10.0, 20.0, 50.0, 50.0)], 0);

    e.apply(env(Command::ResizeCanvas {
        width: 800.0,
        height: 600.0,
    }))
    .unwrap();

    assert_eq!(e.doc_size(), Some((800.0, 600.0)));
    // Layers untouched.
    let a = layer_by(&e, "A");
    assert!(close(a.transform.x, 10.0));
    assert!(close(a.transform.y, 20.0));
    assert_eq!(e.view().layers.len(), 1);
    // The doc-size effect still records one entry with no affected layers.
    assert_eq!(e.entries.len(), 1);
    assert_eq!(e.entries[0].label, "Resize Canvas");
}

#[test]
fn resize_canvas_clears_selection() {
    let mut e = DocumentCore::new();
    e.seed_test_layers(vec![mk("A", 0.0, 0.0, 50.0, 50.0)], 0);
    e.set_engine_selection(Some(SelectionState {
        x: 900.0,
        y: 900.0,
        width: 10.0,
        height: 10.0,
        angle: 0.0,
        shape: Some(SelectionShape::Rect),
        inverted: None,
    }));

    e.apply(env(Command::ResizeCanvas {
        width: 100.0,
        height: 100.0,
    }))
    .unwrap();

    assert!(
        e.selection().is_none(),
        "a shrunken canvas must not keep an out-of-bounds selection"
    );
}

#[test]
fn resize_canvas_non_positive_is_silent_noop() {
    let mut e = DocumentCore::new();
    e.seed_test_layers(vec![mk("A", 10.0, 20.0, 50.0, 50.0)], 0);
    let snap_before = e.layers().to_vec();
    e.apply(env(Command::ResizeCanvas {
        width: -1.0,
        height: 600.0,
    }))
    .unwrap();
    assert_eq!(e.entries.len(), 0);
    assert_eq!(e.version(), 1);
    assert_eq!(e.doc_size(), None);
    assert_eq!(e.layers(), snap_before.as_slice());
}

#[test]
fn resize_canvas_non_finite_rejects() {
    let mut e = DocumentCore::new();
    e.seed_test_layers(vec![mk("A", 10.0, 20.0, 50.0, 50.0)], 0);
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
    e.seed_test_layers(vec![mk("A", 100.0, 200.0, 50.0, 50.0)], 0);

    e.apply(env(Command::CropCanvas {
        x: 10.0,
        y: 20.0,
        width: 500.0,
        height: 400.0,
    }))
    .unwrap();
    assert_eq!(layer_by(&e, "A").transform.x, 90.0);
    assert_eq!(e.doc_size(), Some((500.0, 400.0)));

    e.apply(env(Command::Undo)).unwrap();
    assert!(close(layer_by(&e, "A").transform.x, 100.0));
    assert!(close(layer_by(&e, "A").transform.y, 200.0));
    assert_eq!(e.doc_size(), None, "undo must restore document size too");

    e.apply(env(Command::Redo)).unwrap();
    assert_eq!(layer_by(&e, "A").transform.x, 90.0);
    assert_eq!(
        e.doc_size(),
        Some((500.0, 400.0)),
        "redo must restore document size too"
    );
}

#[test]
fn resize_canvas_undo_redo_restores_doc_size() {
    let mut e = DocumentCore::new();
    e.seed_test_layers(vec![mk("A", 10.0, 20.0, 50.0, 50.0)], 0);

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
fn flatten_then_crop_keeps_doc_dims_coherent() {
    // Flatten then crop: the crop arm syncs the document size to the crop rect
    // even after Flatten minted a new merged layer.
    let mut e = DocumentCore::new();
    // seed_ptz FIRST: the dim doc carries no layers, so the later layer seed
    // survives; seed_ptz only takes a baseline size when none exists.
    e.seed_ptz(canonical_dim_doc());
    e.seed_test_layers(
        vec![mk("A", 0.0, 0.0, 50.0, 50.0), mk("B", 5.0, 5.0, 40.0, 40.0)],
        0,
    );
    e.apply(env(Command::Flatten {
        merged_id: "BG".into(),
    }))
    .unwrap();
    assert_eq!(e.view().layers.len(), 1);

    e.apply(env(Command::CropCanvas {
        x: 0.0,
        y: 0.0,
        width: 300.0,
        height: 200.0,
    }))
    .unwrap();

    assert_eq!(e.doc_size(), Some((300.0, 200.0)));
}

// Document-size state after each canvas arm and its undo/redo walker: the canvas
// arms set the new size, Resize Canvas sets it without touching layers, undo/redo
// restore the previous size, and a metadata undo leaves it unchanged.

#[test]
fn crop_canvas_sets_new_doc_dims() {
    let mut e = DocumentCore::new();
    e.seed_test_layers(vec![mk("A", 0.0, 0.0, 50.0, 50.0)], 0);
    e.apply(env(Command::CropCanvas {
        x: 0.0,
        y: 0.0,
        width: 320.0,
        height: 240.0,
    }))
    .unwrap();
    assert_eq!(e.doc_size(), Some((320.0, 240.0)));
}

#[test]
fn apply_crop_sets_final_target_dims() {
    let mut e = DocumentCore::new();
    e.seed_test_layers(vec![mk("A", 10.0, 10.0, 50.0, 50.0)], 0);
    e.apply(env(Command::ApplyCrop {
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
    assert_eq!(e.doc_size(), Some((200.0, 100.0)));
}

#[test]
fn resize_canvas_sets_dims_without_changing_layers() {
    let mut e = DocumentCore::new();
    e.seed_test_layers(vec![mk("A", 10.0, 20.0, 50.0, 50.0)], 0);
    e.apply(env(Command::ResizeCanvas {
        width: 800.0,
        height: 600.0,
    }))
    .unwrap();
    assert_eq!(e.view().layers.len(), 1);
    assert_eq!(e.doc_size(), Some((800.0, 600.0)));
}

#[test]
fn undo_and_redo_of_resize_restore_dims() {
    let mut e = DocumentCore::new();
    // Seed a baseline size so the undo has a concrete size to restore (not None).
    // seed_ptz first: the dim doc carries no layers, so the later layer seed
    // survives and doc_size keeps its Some((10,10)) baseline.
    e.seed_ptz(canonical_dim_doc());
    e.seed_test_layers(vec![mk("A", 10.0, 20.0, 50.0, 50.0)], 0);
    e.apply(env(Command::ResizeCanvas {
        width: 800.0,
        height: 600.0,
    }))
    .unwrap();

    e.apply(env(Command::Undo)).unwrap();
    assert_eq!(e.doc_size(), Some((10.0, 10.0)));

    e.apply(env(Command::Redo)).unwrap();
    assert_eq!(e.doc_size(), Some((800.0, 600.0)));
}

#[test]
fn undo_of_metadata_keeps_doc_dims() {
    let mut e = DocumentCore::new();
    e.seed_test_layers(vec![mk("A", 100.0, 200.0, 50.0, 50.0)], 0);
    e.apply(env(Command::CropCanvas {
        x: 10.0,
        y: 20.0,
        width: 500.0,
        height: 400.0,
    }))
    .unwrap();
    assert_eq!(e.doc_size(), Some((500.0, 400.0)));

    e.apply(env(Command::Rename {
        id: "A".into(),
        name: "Renamed".into(),
    }))
    .unwrap();
    e.apply(env(Command::Undo)).unwrap();
    assert_eq!(
        e.doc_size(),
        Some((500.0, 400.0)),
        "metadata undo leaves the document size unchanged"
    );
}

#[test]
fn apply_crop_zero_target_is_silent_noop() {
    let mut e = DocumentCore::new();
    e.seed_test_layers(vec![mk("A", 10.0, 10.0, 50.0, 50.0)], 0);
    e.apply(env(Command::ApplyCrop {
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
    assert_eq!(e.view().layers.len(), 1);
    assert_eq!(e.version(), 1, "silent no-op still bumps DV once");
}

#[test]
fn transform_canvas_quarter_turn_orbits_every_layer_and_swaps_dims() {
    let mut e = DocumentCore::new();
    e.seed_ptz(sized_doc(400.0, 300.0));
    let mut locked = mk("B", 100.0, 100.0, 40.0, 40.0);
    locked.locked = true;
    let mut background = mk("bg", 0.0, 0.0, 400.0, 300.0);
    background.is_background = Some(true);
    e.seed_test_layers(vec![mk("A", 0.0, 0.0, 100.0, 50.0), locked, background], 0);

    e.apply(env(Command::TransformCanvas {
        op: CanvasTransform::Rotate90Cw,
    }))
    .unwrap();

    assert_eq!(
        e.doc_size(),
        Some((300.0, 400.0)),
        "dims swap on a quarter turn"
    );
    let a = layer_by(&e, "A");
    // Centre (50, 25) orbits (200, 150) by 90 CW to (275, 50).
    assert!(close(a.transform.x, 225.0), "x={}", a.transform.x);
    assert!(close(a.transform.y, 25.0));
    assert!(close(a.transform.rotation, 90.0));
    let b = layer_by(&e, "B");
    assert!(
        close(b.transform.x, 160.0) && close(b.transform.y, 100.0),
        "locked layers transform too: {:?}",
        b.transform
    );
    let bg = layer_by(&e, "bg");
    assert!(
        close(bg.transform.x, 0.0)
            && close(bg.transform.y, 0.0)
            && close(bg.transform.rotation, 0.0)
            && close(bg.transform.scale_x, 1.0)
            && !bg.transform.flip_h
            && !bg.transform.flip_v,
        "the Background keeps its identity placement: {:?}",
        bg.transform
    );
    assert_eq!((bg.width, bg.height), (300.0, 400.0));

    e.apply(env(Command::Undo)).unwrap();
    assert_eq!(e.doc_size(), Some((400.0, 300.0)));
    assert!(close(layer_by(&e, "A").transform.x, 0.0));
    assert!(close(layer_by(&e, "bg").width, 400.0));

    e.apply(env(Command::Redo)).unwrap();
    assert_eq!(e.doc_size(), Some((300.0, 400.0)));
    assert!(close(layer_by(&e, "A").transform.rotation, 90.0));
}

#[test]
fn transform_canvas_flip_mirrors_the_centre_and_negates_rotation() {
    let mut e = DocumentCore::new();
    e.seed_ptz(sized_doc(400.0, 300.0));
    let mut a = mk("A", 0.0, 0.0, 100.0, 50.0);
    a.transform.rotation = 30.0;
    e.seed_test_layers(vec![a], 0);

    e.apply(env(Command::TransformCanvas {
        op: CanvasTransform::FlipHorizontal,
    }))
    .unwrap();

    assert_eq!(e.doc_size(), Some((400.0, 300.0)), "flips keep the dims");
    let a = layer_by(&e, "A");
    // Centre (50, 25) mirrors about x=200 to (350, 25).
    assert!(close(a.transform.x, 300.0), "x={}", a.transform.x);
    assert!(close(a.transform.y, 0.0));
    assert!(a.transform.flip_h);
    assert!(close(a.transform.rotation, -30.0), "rotation negates");
}

#[test]
fn transform_canvas_180_normalizes_rotation_into_range() {
    let mut e = DocumentCore::new();
    e.seed_ptz(sized_doc(400.0, 300.0));
    let mut a = mk("A", 0.0, 0.0, 100.0, 50.0);
    a.transform.rotation = 150.0;
    e.seed_test_layers(vec![a], 0);

    e.apply(env(Command::TransformCanvas {
        op: CanvasTransform::Rotate180,
    }))
    .unwrap();

    let a = layer_by(&e, "A");
    assert!(close(a.transform.rotation, -30.0), "150 + 180 -> -30");
    // Centre (50, 25) maps to (350, 275).
    assert!(close(a.transform.x, 300.0));
    assert!(close(a.transform.y, 250.0));
}

#[test]
fn transform_canvas_without_document_size_is_a_silent_noop() {
    let mut e = DocumentCore::new();
    e.seed_test_layers(vec![mk("A", 0.0, 0.0, 100.0, 50.0)], 0);
    e.apply(env(Command::TransformCanvas {
        op: CanvasTransform::Rotate90Ccw,
    }))
    .unwrap();
    assert_eq!(e.entries.len(), 0);
    assert!(close(layer_by(&e, "A").transform.x, 0.0));
}

#[test]
fn destructive_crop_accepts_a_quarter_turn_after_a_canvas_rotate() {
    let mut e = DocumentCore::new();
    e.seed_ptz(sized_doc(400.0, 300.0));
    e.seed_test_layers(vec![mk("A", 0.0, 0.0, 400.0, 300.0)], 0);
    e.apply(env(Command::TransformCanvas {
        op: CanvasTransform::Rotate90Cw,
    }))
    .unwrap();

    e.apply(env(Command::ApplyCrop {
        x: 0.0,
        y: 0.0,
        width: 300.0,
        height: 400.0,
        rotation: None,
        target_width: None,
        target_height: None,
        delete_cropped_pixels: true,
        fill_background: None,
    }))
    .expect("a grid-aligned quarter turn is a valid destructive crop");
}

#[test]
fn transform_canvas_after_resize_keeps_a_smaller_background_orbitable() {
    let mut e = DocumentCore::new();
    e.seed_ptz(sized_doc(400.0, 300.0));
    let mut background = mk("bg", 0.0, 0.0, 400.0, 300.0);
    background.is_background = Some(true);
    e.seed_test_layers(vec![background], 0);
    e.apply(env(Command::ResizeCanvas {
        width: 800.0,
        height: 600.0,
    }))
    .unwrap();

    e.apply(env(Command::TransformCanvas {
        op: CanvasTransform::Rotate90Cw,
    }))
    .unwrap();

    assert_eq!(e.doc_size(), Some((600.0, 800.0)));
    let background = layer_by(&e, "bg");
    assert_eq!(
        (background.width, background.height),
        (400.0, 300.0),
        "a Background that no longer spans the canvas keeps its buffer"
    );
    assert!(close(background.transform.rotation, 90.0));
    assert!(
        e.pending_canvas_transform.is_empty(),
        "no pixel remap is planned for a non-canonical Background"
    );
}

#[test]
fn transform_canvas_orbits_a_background_with_a_moved_transform() {
    let mut e = DocumentCore::new();
    e.seed_ptz(sized_doc(400.0, 300.0));
    let mut background = mk("bg", 0.0, 0.0, 400.0, 300.0);
    background.is_background = Some(true);
    e.seed_test_layers(vec![background], 0);
    e.apply(env(Command::TransformLayer {
        id: "bg".into(),
        transform: TransformPatch {
            x: 50.0,
            y: 0.0,
            scale_x: 1.0,
            scale_y: 1.0,
            rotation: 0.0,
            flip_h: None,
            flip_v: None,
        },
    }))
    .unwrap();

    e.apply(env(Command::TransformCanvas {
        op: CanvasTransform::Rotate90Cw,
    }))
    .unwrap();

    assert!(
        e.pending_canvas_transform.is_empty(),
        "a moved Background gets no pixel remap"
    );
    let background = layer_by(&e, "bg");
    assert_eq!(
        (background.width, background.height),
        (400.0, 300.0),
        "the identity buffer is not remapped in place"
    );
    assert!(
        close(background.transform.rotation, 90.0),
        "it orbits like any other layer: {:?}",
        background.transform
    );
}

#[test]
fn transform_canvas_measures_point_text_with_inter() {
    let mut e = DocumentCore::new();
    e.seed_ptz(sized_doc(400.0, 300.0));
    let mut data = super::commands::text_data();
    data.font_family = "Inter".into();
    let (ink_w, ink_h, _) = crate::render::rasterize_text_preview(&data, Some(crate::INTER))
        .expect("point text has ink");
    // The expected ink above loaded Inter; start the production call cold.
    photrez_render::reset_font_cache_for_test();
    let mut text = mk("T", 0.0, 0.0, 100.0, 20.0);
    text.layer_type = LayerType::Text;
    text.text_data = Some(data);
    e.seed_test_layers(vec![text], 0);

    e.apply(env(Command::TransformCanvas {
        op: CanvasTransform::Rotate180,
    }))
    .unwrap();

    let text = layer_by(&e, "T");
    assert!(
        close(text.transform.x, 400.0 - f64::from(ink_w)),
        "x={} expected {}",
        text.transform.x,
        400.0 - f64::from(ink_w)
    );
    assert!(
        close(text.transform.y, 300.0 - f64::from(ink_h)),
        "y={}",
        text.transform.y
    );
}

#[test]
fn destructive_crop_rejects_a_rotated_layer_that_leaves_the_output() {
    let mut e = DocumentCore::new();
    e.seed_ptz(sized_doc(400.0, 300.0));
    e.seed_test_layers(vec![mk("A", 0.0, 0.0, 400.0, 300.0)], 0);
    e.apply(env(Command::TransformCanvas {
        op: CanvasTransform::Rotate90Cw,
    }))
    .unwrap();

    let res = e.apply(env(Command::ApplyCrop {
        x: 0.0,
        y: 0.0,
        width: 100.0,
        height: 100.0,
        rotation: None,
        target_width: None,
        target_height: None,
        delete_cropped_pixels: true,
        fill_background: None,
    }));
    assert!(
        res.is_err(),
        "a rotated layer mostly outside the output must not be destructively cropped"
    );
}

#[test]
fn destructive_crop_refuses_scaled_quarter_turn_layer_clipping_output() {
    let mut e = DocumentCore::new();
    e.seed_ptz(sized_doc(200.0, 200.0));
    let mut layer = mk("A", 0.0, 40.0, 100.0, 20.0);
    layer.transform.scale_x = 2.0;
    layer.transform.scale_y = 1.0;
    layer.transform.rotation = 90.0;
    e.seed_test_layers(vec![layer], 0);

    // Visual span: X [90, 110], Y [-50, 150]; crop 100x120 clips both axes.
    let res = e.apply(env(Command::ApplyCrop {
        x: 0.0,
        y: 0.0,
        width: 100.0,
        height: 120.0,
        rotation: None,
        target_width: None,
        target_height: None,
        delete_cropped_pixels: true,
        fill_background: None,
    }));
    assert!(
        res.is_err(),
        "scaled 90-degree rotated raster extending outside the crop must be refused"
    );
}

#[test]
fn destructive_crop_accepts_scaled_quarter_turn_layer_fully_inside_output() {
    let mut e = DocumentCore::new();
    e.seed_ptz(sized_doc(200.0, 220.0));
    let mut layer = mk("A", 0.0, 40.0, 100.0, 20.0);
    layer.transform.scale_x = 2.0;
    layer.transform.scale_y = 1.0;
    layer.transform.rotation = 90.0;
    e.seed_test_layers(vec![layer], 0);

    // Visual span: X [90, 110], Y [-50, 150] maps to X [50, 70], Y [10, 210] in 120x220.
    e.apply(env(Command::ApplyCrop {
        x: 40.0,
        y: -60.0,
        width: 120.0,
        height: 220.0,
        rotation: None,
        target_width: None,
        target_height: None,
        delete_cropped_pixels: true,
        fill_background: None,
    }))
    .expect("scaled 90-degree rotated raster completely inside output must be accepted");
}

#[test]
fn destructive_crop_accepts_negative_offset_rounding_residue() {
    let mut e = DocumentCore::new();
    e.seed_ptz(sized_doc(100.0, 20.0));
    e.seed_test_layers(vec![mk("A", 0.0, 0.0, 100.0, 20.0)], 0);

    // Shifts layer to new_x = -(1.0 - 1e-12), which is aligned under rem_euclid.
    e.apply(env(Command::ApplyCrop {
        x: 1.0 - 1e-12,
        y: 0.0,
        width: 80.0,
        height: 20.0,
        rotation: None,
        target_width: None,
        target_height: None,
        delete_cropped_pixels: true,
        fill_background: None,
    }))
    .expect("negative offset within rounding tolerance of a grid line must be accepted");
}
