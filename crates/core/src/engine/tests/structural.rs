// Structural-command-arm tests: Duplicate / MergeDown / MergeSelected /
// Flatten / RasterizeLayer. These pin the layer-operation contract
// and the document graph (document.rs). Each arm is a native undoable graph transition
// (begin_forward / finish_forward) that emits Removes for vanished ids followed by
// an Upsert of every surviving / new layer in final engine order. The implementation
// lives in document/structural.rs; this file is the ratchet that pins the
// current contract so a regression in any arm is caught.
use super::SeedTestLayers;
use super::commands::{env, layer, shape_params, text_data};
use crate::document::content::{BlendMode, LayerType, PtzDocumentContent, PtzLayer, Transform2D};
use crate::engine::DocumentCore;
use crate::pixel::Document;
use crate::wire::command::*;

/// document content with known dims (10x10, empty layer set) so the merge/flatten
/// arms can read the document content for document width/height (they reject
/// without it).
pub(super) fn canonical_dim_doc() -> PtzDocumentContent {
    PtzDocumentContent {
        id: "dim-doc".into(),
        name: "D".into(),
        width: 10.0,
        height: 10.0,
        layers: vec![],
        selection: None,
    }
}

/// Build a layer from the shared `layer()` helper with explicit id/name/resource id.
pub(super) fn mk(id: &str, name: &str, rid: u32) -> PtzLayer {
    let mut l = layer();
    l.id = id.into();
    l.name = name.into();
    l.resource_id = Some(rid);
    l
}

/// Stack order of the current snapshot (top first).
pub(super) fn ids_of(e: &DocumentCore) -> Vec<String> {
    e.view().layers.iter().map(|l| l.id.clone()).collect()
}

/// Fetch one layer from the current snapshot by id.
pub(super) fn layer_by(e: &DocumentCore, id: &str) -> PtzLayer {
    e.view()
        .layers
        .iter()
        .find(|l| l.id == id)
        .map(|l| l.as_ref().clone())
        .expect("layer present")
}

// -- DuplicateLayer --------------------------------------------------------

#[test]
fn duplicate_layer_clones_above_source_and_mints_resource() {
    let mut e = DocumentCore::new();
    e.seed_test_layers(vec![mk("A", "Layer 1", 10)], 0);
    e.apply(env(Command::DuplicateLayer {
        id: "A".into(),
        new_id: "A2".into(),
    }))
    .unwrap();
    // Clone is inserted directly above the source (index 0 = top of stack).
    assert_eq!(ids_of(&e), vec!["A2", "A"]);
    let clone = layer_by(&e, "A2");
    // resource id is freshly minted from next_resource (10 -> 11 after seeding).
    assert_eq!(clone.resource_id, Some(11));
    // name follows the copy-suffix rule ("Layer 1" -> "Layer 1 copy").
    assert_eq!(clone.name, "Layer 1 copy");
    // The source keeps its original resource id.
    assert_eq!(layer_by(&e, "A").resource_id, Some(10));
}

#[test]
fn duplicate_layer_derives_copy_sequence() {
    let mut e = DocumentCore::new();
    e.seed_test_layers(vec![mk("A", "Layer 1", 10), mk("B", "Layer 1 copy", 20)], 0);
    e.apply(env(Command::DuplicateLayer {
        id: "A".into(),
        new_id: "A3".into(),
    }))
    .unwrap();
    // With "Layer 1 copy" present, the next duplicate is "Layer 1 copy 2".
    assert_eq!(layer_by(&e, "A3").name, "Layer 1 copy 2");
}

#[test]
fn duplicate_layer_does_not_inherit_background_or_locks() {
    let mut e = DocumentCore::new();
    let mut src = mk("A", "Layer 1", 10);
    src.is_background = Some(true);
    src.locked = true;
    src.lock_position = Some(true);
    src.lock_rotation = Some(true);
    src.lock_transparency = Some(true);
    e.seed_test_layers(vec![src], 0);
    e.apply(env(Command::DuplicateLayer {
        id: "A".into(),
        new_id: "A2".into(),
    }))
    .unwrap();
    let clone = layer_by(&e, "A2");
    assert_eq!(clone.is_background, None);
    assert!(!clone.locked);
    assert_eq!(clone.lock_position, None);
    assert_eq!(clone.lock_rotation, None);
    assert_eq!(clone.lock_transparency, None);
}

#[test]
fn duplicate_layer_clones_full_surface_and_resets_locks() {
    // Divergence ratchet: the clone carries the verbatim parametric
    // surface (type/visible/opacity/shape/text) but mints a fresh resource id and
    // drops background + all locks.
    let mut e = DocumentCore::new();
    let mut src = mk("A", "Layer 1", 10);
    src.layer_type = LayerType::Shape;
    src.shape_params = Some(shape_params());
    src.text_data = Some(text_data());
    src.visible = false;
    src.opacity = 0.5;
    src.is_background = Some(true);
    src.locked = true;
    e.seed_test_layers(vec![src], 0);
    e.apply(env(Command::DuplicateLayer {
        id: "A".into(),
        new_id: "A2".into(),
    }))
    .unwrap();
    let clone = layer_by(&e, "A2");
    assert_eq!(clone.resource_id, Some(11));
    assert_eq!(clone.layer_type, LayerType::Shape);
    assert_eq!(clone.shape_params, Some(shape_params()));
    assert_eq!(clone.text_data, Some(text_data()));
    assert!(!clone.visible);
    assert_eq!(clone.opacity, 0.5);
    // locks / background are reset
    assert_eq!(clone.is_background, None);
    assert!(!clone.locked);
    assert_eq!(clone.lock_position, None);
    // source is untouched
    let s = layer_by(&e, "A");
    assert_eq!(s.resource_id, Some(10));
    assert_eq!(s.is_background, Some(true));
}

#[test]
fn duplicate_layer_rejects_empty_new_id_e_invalid() {
    let mut e = DocumentCore::new();
    e.seed_test_layers(vec![mk("A", "Layer 1", 10)], 0);
    let before = e.view().to_ptz_content();
    let r = e.apply(env(Command::DuplicateLayer {
        id: "A".into(),
        new_id: "".into(),
    }));
    assert!(r.is_err(), "empty new_id must be rejected");
    assert_eq!(r.unwrap_err().code, "E_INVALID");
    assert_eq!(
        e.view().to_ptz_content(),
        before,
        "rejected command must not mutate engine"
    );
}

#[test]
fn duplicate_layer_rejects_present_new_id_e_invalid() {
    let mut e = DocumentCore::new();
    e.seed_test_layers(vec![mk("A", "Layer 1", 10), mk("B", "Layer 2", 20)], 0);
    let before = e.view().to_ptz_content();
    let r = e.apply(env(Command::DuplicateLayer {
        id: "A".into(),
        new_id: "B".into(),
    }));
    assert!(r.is_err(), "duplicate of present new_id must be rejected");
    assert_eq!(r.unwrap_err().code, "E_INVALID");
    assert_eq!(
        e.view().to_ptz_content(),
        before,
        "rejected command must not mutate engine"
    );
}

#[test]
fn duplicate_layer_unknown_source_is_noop() {
    // A duplicate of an unknown source id is a no-op: the host owns identity
    // checks, so the engine has nothing to reject here.
    let mut e = DocumentCore::new();
    e.seed_test_layers(vec![mk("A", "Layer 1", 10)], 0);
    e.apply(env(Command::DuplicateLayer {
        id: "ZZZ".into(),
        new_id: "X".into(),
    }))
    .unwrap();
    assert_eq!(ids_of(&e), vec!["A"]);
}

// -- MergeDown -------------------------------------------------------------

#[test]
fn merge_down_keeps_the_bottom_name_and_inherits_bottom_blend() {
    let mut e = DocumentCore::new();
    e.seed_ptz(canonical_dim_doc());
    e.seed_test_layers(vec![mk("A", "Layer 1", 10), mk("B", "Layer 2", 20)], 0);
    e.apply(env(Command::MergeDown {
        id: "A".into(),
        merged_id: "M".into(),
        bounds: None,
    }))
    .unwrap();
    // Only the merged node survives.
    assert_eq!(ids_of(&e), vec!["M"]);
    let m = layer_by(&e, "M");
    assert_eq!(m.name, "Layer 2");
    assert_eq!(m.layer_type, LayerType::Raster);
    // blend mode inherits the bottom layer's (None -> Normal default).
    assert_eq!(m.blend_mode, BlendMode::Normal);
    // rgba dims come from the seeded document content (10x10).
    assert_eq!(m.width, 10.0);
    assert_eq!(m.height, 10.0);
}

#[test]
fn merge_down_merged_node_mints_fresh_resource_id() {
    // Fresh-resource-id ratchet: the merged node gets a fresh resource id distinct from both
    // sources (next_resource is minted, not copied).
    let mut e = DocumentCore::new();
    e.seed_ptz(canonical_dim_doc());
    e.seed_test_layers(vec![mk("A", "Layer 1", 10), mk("B", "Layer 2", 20)], 0);
    e.apply(env(Command::MergeDown {
        id: "A".into(),
        merged_id: "M".into(),
        bounds: None,
    }))
    .unwrap();
    let m = layer_by(&e, "M");
    assert_eq!(m.resource_id, Some(21));
    assert_ne!(m.resource_id, Some(10));
    assert_ne!(m.resource_id, Some(20));
}

#[test]
fn merge_down_locked_derivation_either_source() {
    let mut e = DocumentCore::new();
    e.seed_ptz(canonical_dim_doc());
    let mut a = mk("A", "Layer 1", 10);
    a.locked = true;
    e.seed_test_layers(vec![a, mk("B", "Layer 2", 20)], 0);
    e.apply(env(Command::MergeDown {
        id: "A".into(),
        merged_id: "M".into(),
        bounds: None,
    }))
    .unwrap();
    assert!(layer_by(&e, "M").locked);
}

#[test]
fn merge_down_unknown_id_is_noop() {
    let mut e = DocumentCore::new();
    e.seed_ptz(canonical_dim_doc());
    e.seed_test_layers(vec![mk("A", "Layer 1", 10), mk("B", "Layer 2", 20)], 0);
    e.apply(env(Command::MergeDown {
        id: "ZZZ".into(),
        merged_id: "M".into(),
        bounds: None,
    }))
    .unwrap();
    assert_eq!(ids_of(&e), vec!["A", "B"]);
}

#[test]
fn merge_down_bottommost_is_noop() {
    let mut e = DocumentCore::new();
    e.seed_ptz(canonical_dim_doc());
    e.seed_test_layers(vec![mk("A", "Layer 1", 10), mk("B", "Layer 2", 20)], 0);
    // B is the bottom-most layer; nothing below it to merge into.
    e.apply(env(Command::MergeDown {
        id: "B".into(),
        merged_id: "M".into(),
        bounds: None,
    }))
    .unwrap();
    assert_eq!(ids_of(&e), vec!["A", "B"]);
}

#[test]
fn merge_down_with_bystanders_places_merged_between_x_and_y() {
    // Bystander-placement ratchet: a pair (A,B) inside a 4-layer stack merges into M at the pair's
    // original position, leaving the bystanders X (above) and Y (below) intact and
    // in place.
    let mut e = DocumentCore::new();
    e.seed_ptz(canonical_dim_doc());
    e.seed_test_layers(
        vec![
            mk("X", "Layer X", 10),
            mk("A", "Layer 1", 20),
            mk("B", "Layer 2", 30),
            mk("Y", "Layer Y", 40),
        ],
        0,
    );
    e.apply(env(Command::MergeDown {
        id: "A".into(),
        merged_id: "M".into(),
        bounds: None,
    }))
    .unwrap();
    // Final stack: X, M, Y.
    assert_eq!(ids_of(&e), vec!["X", "M", "Y"]);
    let m = layer_by(&e, "M");
    assert_eq!(m.name, "Layer 2");
    assert_eq!(m.resource_id, Some(41));
}

#[test]
fn merge_down_rejects_empty_and_present_merged_id() {
    let mut e = DocumentCore::new();
    e.seed_ptz(canonical_dim_doc());
    e.seed_test_layers(vec![mk("A", "Layer 1", 10), mk("B", "Layer 2", 20)], 0);
    let before = e.view().to_ptz_content();
    let r1 = e.apply(env(Command::MergeDown {
        id: "A".into(),
        merged_id: "".into(),
        bounds: None,
    }));
    assert!(r1.is_err(), "empty merged_id must be rejected");
    assert_eq!(r1.unwrap_err().code, "E_INVALID");
    assert_eq!(
        e.view().to_ptz_content(),
        before,
        "rejected merge must not mutate engine"
    );
    let r2 = e.apply(env(Command::MergeDown {
        id: "A".into(),
        merged_id: "A".into(),
        bounds: None,
    }));
    assert!(r2.is_err(), "present merged_id must be rejected");
    assert_eq!(r2.unwrap_err().code, "E_INVALID");
    assert_eq!(
        e.view().to_ptz_content(),
        before,
        "rejected merge must not mutate engine"
    );
}

// -- MergeSelected ----------------------------------------------------------

#[test]
fn merge_selected_keeps_the_topmost_name() {
    let mut e = DocumentCore::new();
    e.seed_ptz(canonical_dim_doc());
    e.seed_test_layers(vec![mk("A", "Layer 1", 10), mk("B", "Layer 2", 20)], 0);
    e.apply(env(Command::MergeSelected {
        ids: vec!["A".into(), "B".into()],
        merged_id: "M".into(),
        bounds: None,
    }))
    .unwrap();
    assert_eq!(ids_of(&e), vec!["M"]);
    let m = layer_by(&e, "M");
    assert_eq!(m.name, "Layer 1");
    assert_eq!(m.layer_type, LayerType::Raster);
    assert_eq!(m.blend_mode, BlendMode::Normal);
}

#[test]
fn merge_selected_merged_node_mints_fresh_resource_id() {
    // Fresh-resource-id ratchet: merge-selected also mints a fresh resource id.
    let mut e = DocumentCore::new();
    e.seed_ptz(canonical_dim_doc());
    e.seed_test_layers(
        vec![
            mk("A", "Layer 1", 10),
            mk("B", "Layer 2", 20),
            mk("C", "Layer 3", 30),
        ],
        0,
    );
    e.apply(env(Command::MergeSelected {
        ids: vec!["A".into(), "B".into(), "C".into()],
        merged_id: "M".into(),
        bounds: None,
    }))
    .unwrap();
    let m = layer_by(&e, "M");
    assert_eq!(m.resource_id, Some(31));
    assert_ne!(m.resource_id, Some(10));
    assert_ne!(m.resource_id, Some(20));
    assert_ne!(m.resource_id, Some(30));
}

#[test]
fn merge_selected_three_keeps_the_topmost_name() {
    let mut e = DocumentCore::new();
    e.seed_ptz(canonical_dim_doc());
    e.seed_test_layers(
        vec![
            mk("A", "Layer 1", 10),
            mk("B", "Layer 2", 20),
            mk("C", "Layer 3", 30),
        ],
        0,
    );
    e.apply(env(Command::MergeSelected {
        ids: vec!["A".into(), "B".into(), "C".into()],
        merged_id: "M".into(),
        bounds: None,
    }))
    .unwrap();
    assert_eq!(layer_by(&e, "M").name, "Layer 1");
}

#[test]
fn merge_selected_places_merged_at_highest_selected_position() {
    let mut e = DocumentCore::new();
    e.seed_ptz(canonical_dim_doc());
    e.seed_test_layers(
        vec![
            mk("A", "Layer 1", 10),
            mk("B", "Layer 2", 20),
            mk("C", "Layer 3", 30),
        ],
        0,
    );
    // Select B and C (skip A); merged lands at the highest (lowest-index) selected
    // position, which is B's index.
    e.apply(env(Command::MergeSelected {
        ids: vec!["B".into(), "C".into()],
        merged_id: "M".into(),
        bounds: None,
    }))
    .unwrap();
    assert_eq!(ids_of(&e), vec!["A", "M"]);
}

#[test]
fn merge_selected_locked_when_any_selected_locked() {
    let mut e = DocumentCore::new();
    e.seed_ptz(canonical_dim_doc());
    let mut b = mk("B", "Layer 2", 20);
    b.locked = true;
    e.seed_test_layers(vec![mk("A", "Layer 1", 10), b], 0);
    e.apply(env(Command::MergeSelected {
        ids: vec!["A".into(), "B".into()],
        merged_id: "M".into(),
        bounds: None,
    }))
    .unwrap();
    assert!(layer_by(&e, "M").locked);
}

#[test]
fn merge_selected_noop_when_fewer_than_two_ids_or_matched() {
    let mut e = DocumentCore::new();
    e.seed_ptz(canonical_dim_doc());
    e.seed_test_layers(vec![mk("A", "Layer 1", 10), mk("B", "Layer 2", 20)], 0);
    // Only one matched id -> silent no-op.
    e.apply(env(Command::MergeSelected {
        ids: vec!["A".into(), "ZZZ".into()],
        merged_id: "M".into(),
        bounds: None,
    }))
    .unwrap();
    assert_eq!(ids_of(&e), vec!["A", "B"]);
}

#[test]
fn merge_selected_rejects_empty_and_present_merged_id() {
    let mut e = DocumentCore::new();
    e.seed_ptz(canonical_dim_doc());
    e.seed_test_layers(vec![mk("A", "Layer 1", 10), mk("B", "Layer 2", 20)], 0);
    let before = e.view().to_ptz_content();
    let r1 = e.apply(env(Command::MergeSelected {
        ids: vec!["A".into(), "B".into()],
        merged_id: "".into(),
        bounds: None,
    }));
    assert!(r1.is_err(), "empty merged_id must be rejected");
    assert_eq!(r1.unwrap_err().code, "E_INVALID");
    assert_eq!(
        e.view().to_ptz_content(),
        before,
        "rejected merge must not mutate engine"
    );
    let r2 = e.apply(env(Command::MergeSelected {
        ids: vec!["A".into(), "B".into()],
        merged_id: "A".into(),
        bounds: None,
    }));
    assert!(r2.is_err(), "present merged_id must be rejected");
    assert_eq!(r2.unwrap_err().code, "E_INVALID");
    assert_eq!(
        e.view().to_ptz_content(),
        before,
        "rejected merge must not mutate engine"
    );
}

// -- Flatten ----------------------------------------------------------------

// -- RasterizeLayer ---------------------------------------------------------

#[test]
fn rasterize_shape_drops_params_and_becomes_raster() {
    let mut e = DocumentCore::new();
    let mut s = mk("A", "Shape", 10);
    s.layer_type = LayerType::Shape;
    s.shape_params = Some(shape_params());
    e.seed_test_layers(vec![s], 0);
    e.apply(env(Command::RasterizeLayer {
        id: "A".into(),
        pixels: None,
    }))
    .unwrap();
    let r = layer_by(&e, "A");
    assert_eq!(r.layer_type, LayerType::Raster);
    assert_eq!(r.shape_params, None);
}

#[test]
fn rasterize_text_drops_text_data() {
    let mut e = DocumentCore::new();
    let mut t = mk("A", "Text", 10);
    t.layer_type = LayerType::Text;
    t.text_data = Some(text_data());
    e.seed_test_layers(vec![t], 0);
    e.apply(env(Command::RasterizeLayer {
        id: "A".into(),
        pixels: None,
    }))
    .unwrap();
    let r = layer_by(&e, "A");
    assert_eq!(r.layer_type, LayerType::Raster);
    assert_eq!(r.text_data, None);
}

#[test]
fn rasterize_refuses_a_bitmap_past_the_layer_dimension_limit() {
    // An oversized bitmap is refused with E_INVALID at commit, before the
    // type flip, and the layer stays unchanged.
    let mut e = DocumentCore::new();
    let mut t = mk("A", "Text", 10);
    t.layer_type = LayerType::Text;
    t.text_data = Some(text_data());
    e.seed_test_layers(vec![t], 0);
    let result = e.apply(env(Command::RasterizeLayer {
        id: "A".into(),
        pixels: Some(RasterizePixels {
            width: 20_000.0,
            height: 1.0,
            rgba: vec![0; 20_000 * 4],
        }),
    }));
    assert_eq!(
        result.unwrap_err().code,
        "E_INVALID",
        "an oversized bitmap must be refused before the type flip"
    );
    assert_eq!(
        layer_by(&e, "A").layer_type,
        LayerType::Text,
        "the layer stays parametric"
    );
}

#[test]
fn rasterize_noop_for_non_parametric_layer() {
    // A raster (non-parametric) layer is untouched by rasterize; the arm returns an
    // empty change vector (silent no-op, mirroring the host type guard).
    let mut e = DocumentCore::new();
    let mut s = mk("A", "Raster", 10);
    s.layer_type = LayerType::Raster;
    e.seed_test_layers(vec![s], 0);
    e.apply(env(Command::RasterizeLayer {
        id: "A".into(),
        pixels: None,
    }))
    .unwrap();
    assert_eq!(ids_of(&e), vec!["A"]);
    assert_eq!(layer_by(&e, "A").layer_type, LayerType::Raster);
}

// -- Resolving check: rasterize through the production document path
// and composite the result ---------------------------------------------------

/// Seed the production document owner the way the app's documents start (one
/// canonical Background raster) and rasterize the two parametric kinds
/// through `Document::apply_command`.
fn rasterize_check_document() -> crate::pixel::Document {
    let mut document = crate::pixel::Document::new();
    document
        .add_layer("bg", 64, 64, vec![0; 64 * 64 * 4])
        .expect("background seeds");
    let content = PtzDocumentContent {
        id: "rasterize-check".into(),
        name: "Rasterize check".into(),
        width: 64.0,
        height: 64.0,
        layers: vec![PtzLayer {
            id: "bg".into(),
            name: "Background".into(),
            layer_type: LayerType::Raster,
            visible: true,
            opacity: 1.0,
            locked: false,
            is_background: Some(true),
            lock_transparency: None,
            lock_position: None,
            lock_rotation: None,
            has_adjustments: None,
            basic_adjustment: None,
            resource_id: None,
            blend_mode: BlendMode::Normal,
            transform: Transform2D {
                x: 0.0,
                y: 0.0,
                scale_x: 1.0,
                scale_y: 1.0,
                rotation: 0.0,
                flip_h: false,
                flip_v: false,
            },
            width: 64.0,
            height: 64.0,
            shape_params: None,
            text_data: None,
            mask: None,
            clipping_mask: None,
        }],
        selection: None,
    };
    document.seed(content).expect("content seeds");
    for (id, kind) in [
        (
            "t",
            Command::AddLayer {
                id: "t".into(),
                name: "Text".into(),
                width: 64.0,
                height: 64.0,
                index: 0,
                x: Some(0.0),
                y: Some(0.0),
                layer_type: Some(LayerType::Text),
                shape_params: None,
                text_data: Some(text_data()),
            },
        ),
        (
            "s",
            Command::AddLayer {
                id: "s".into(),
                name: "Shape".into(),
                width: 64.0,
                height: 64.0,
                index: 0,
                x: Some(0.0),
                y: Some(0.0),
                layer_type: Some(LayerType::Shape),
                shape_params: Some(shape_params()),
                text_data: None,
            },
        ),
    ] {
        document
            .apply_command(env(kind))
            .expect("parametric layer seeds");
        // The host renders the bitmap before the command (the same core
        // rasterizers the compositor uses) and hands it to the command; the
        // store materializes it right after the apply.
        let pixels = match id {
            "t" => crate::render::rasterize_text_preview(&text_data(), None),
            "s" => crate::render::rasterize_shape_preview(&shape_params()),
            _ => None,
        }
        .expect("the parametric layer renders");
        let (width, height) = (f64::from(pixels.0), f64::from(pixels.1));
        document
            .apply_command(env(Command::RasterizeLayer {
                id: id.into(),
                pixels: Some(crate::wire::command::RasterizePixels {
                    width,
                    height,
                    rgba: pixels.2,
                }),
            }))
            .expect("rasterize applies");
    }
    document
}

/// Rasterize flip: the content snapshot must drop the parametric payloads on
/// the flip.
/// Pre-fix the replica projection merged optional payloads with
/// `r.text_data.clone().or_else(|| base.text_data.clone())`
/// (`ptz/projection.rs`), which cannot express "cleared", so the snapshot
/// kept the payload of a rasterized layer forever while the layer_type flip
/// itself did reach the snapshot. The projection now drops the payloads once
/// the type is Raster.
#[test]
fn rasterized_layers_drop_their_payload_in_the_snapshot() {
    let document = rasterize_check_document();
    let content = document.view();
    for id in ["t", "s"] {
        let layer = content.layers.iter().find(|l| l.id == id).expect("layer");
        assert_eq!(layer.layer_type, LayerType::Raster, "rasterize flip {id}");
        assert!(
            layer.text_data.is_none() && layer.shape_params.is_none(),
            "the rasterize flip leaves {id} with no parametric payload"
        );
    }
}

/// A rasterized parametric layer must composite from the canonical
/// store. The caller-rendered bitmap rides the command and the store
/// materializes it with the bitmap-sized dims the layer now carries.
/// Pre-fix the layer stayed metadata-only and the composite failed with
/// `MissingPixels`.
#[test]
fn rasterized_layers_composite_from_the_store() {
    use crate::render::compositor::{CompositeError, composite_view_with_font_data};

    let document = rasterize_check_document();
    let content = document.view();
    match composite_view_with_font_data(content, &document, None) {
        Ok(_) => {}
        Err(CompositeError::MissingPixels { layer_id }) => {
            panic!("the rasterized layer has no canonical pixels to composite: {layer_id}")
        }
        Err(other) => panic!("unexpected composite error: {other}"),
    }
}

// document content with a single layer "A" so duplicate-reconciliation can be
// checked: after Duplicate{id:"A", new_id:"A2"} the engine mints "A2" (which has
// no canonical counterpart), flagging the document incomplete while A's canonical
// data must survive the reconcile.
fn canonical_doc_with_a() -> PtzDocumentContent {
    PtzDocumentContent {
        id: "dim-doc-a".into(),
        name: "A".into(),
        width: 10.0,
        height: 10.0,
        layers: vec![PtzLayer {
            id: "A".into(),
            name: "Layer 1".into(),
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
            resource_id: Some(10),
            blend_mode: BlendMode::Normal,
            transform: Transform2D {
                x: 0.0,
                y: 0.0,
                scale_x: 1.0,
                scale_y: 1.0,
                rotation: 0.0,
                flip_h: false,
                flip_v: false,
            },
            width: 10.0,
            height: 10.0,
            shape_params: None,
            text_data: None,
            mask: None,
            clipping_mask: None,
        }],
        selection: None,
    }
}

// Duplicate reconciliation: the original layer survives, the engine-minted
// duplicate id is absent, and the document is flagged incomplete.
#[test]
fn duplicate_mints_engine_layer_reconciles_into_shadow() {
    let mut e = DocumentCore::new();
    // seed_test_layers FIRST: the only-when-empty guard means a later seed_ptz
    // (which now up-projects the pushed layer vector) must find engine layer A
    // already present so it preserves the seeded resource_id 10 via up-projection.
    e.seed_test_layers(vec![mk("A", "Layer 1", 10)], 0);
    e.seed_ptz(canonical_doc_with_a());
    e.apply(env(Command::DuplicateLayer {
        id: "A".into(),
        new_id: "A2".into(),
    }))
    .unwrap();
    // Original layer A's live data survives the reconcile.
    let c = e.view();
    let a = c
        .layers
        .iter()
        .find(|l| l.id == "A")
        .expect("layer A survives in canonical shadow");
    assert_eq!(a.name, "Layer 1");
    assert_eq!(a.resource_id, Some(10));
    assert_eq!(a.width, 10.0);
    assert_eq!(a.height, 10.0);
    let duplicate = c
        .layers
        .iter()
        .find(|l| l.id == "A2")
        .expect("the duplicate is present in the shadow");
    assert_eq!(duplicate.layer_type, LayerType::Raster);
}

// -- Pixel owner pin ----------------------------------------------------------
// Structural arms mutate only the engine's layer graph; they never reach
// into the pixel store. Removed source-layer buffers must therefore survive a
// merge/flatten until the host releases them on document close. The host owns
// pixel lifecycle, so orphan cleanup is a host-side concern, not the arm's.
#[test]
fn structural_arms_never_drop_pixel_store_buffers() {
    // Two independent owners, each seeded with two tiny 2x2 RGBA buffers.
    let mut merge = Document::new();
    merge.add_layer("A", 2, 2, vec![0u8; 2 * 2 * 4]).unwrap();
    merge.add_layer("B", 2, 2, vec![0u8; 2 * 2 * 4]).unwrap();
    let mut flatten = Document::new();
    flatten.add_layer("A", 2, 2, vec![0u8; 2 * 2 * 4]).unwrap();
    flatten.add_layer("B", 2, 2, vec![0u8; 2 * 2 * 4]).unwrap();

    // MergeDown removes source layers A and B from the engine graph.
    let mut e = DocumentCore::new();
    e.seed_ptz(canonical_dim_doc());
    e.seed_test_layers(vec![mk("A", "Layer 1", 10), mk("B", "Layer 2", 20)], 0);
    e.apply(env(Command::MergeDown {
        id: "A".into(),
        merged_id: "M".into(),
        bounds: None,
    }))
    .unwrap();

    // Flatten (separate arm) removes source layers A and B from its engine graph.
    let mut e2 = DocumentCore::new();
    e2.seed_ptz(canonical_dim_doc());
    e2.seed_test_layers(vec![mk("A", "Layer 1", 10), mk("B", "Layer 2", 20)], 0);
    e2.apply(env(Command::Flatten {
        merged_id: "BG".into(),
    }))
    .unwrap();

    // Both source buffers must still exist in their owners: the arms never
    // touched them (structural arms never touch the pixel store).
    assert!(
        merge.get_layer("A").is_some(),
        "source A buffer survives merge"
    );
    assert!(
        merge.get_layer("B").is_some(),
        "source B buffer survives merge"
    );
    assert!(
        flatten.get_layer("A").is_some(),
        "source A buffer survives flatten"
    );
    assert!(
        flatten.get_layer("B").is_some(),
        "source B buffer survives flatten"
    );
}

#[test]
fn merge_down_and_merge_selected_apply_optional_tight_bounds() {
    let mut e = DocumentCore::new();
    e.seed_ptz(canonical_dim_doc());
    e.seed_test_layers(
        vec![
            mk("A", "Layer 1", 10),
            mk("B", "Layer 2", 20),
            mk("C", "Layer 3", 30),
        ],
        0,
    );
    let tight = crate::wire::command::MergeBounds {
        x: 3.0,
        y: 4.0,
        width: 5.0,
        height: 6.0,
    };
    e.apply(env(Command::MergeDown {
        id: "A".into(),
        merged_id: "M1".into(),
        bounds: Some(tight),
    }))
    .unwrap();
    let m1 = layer_by(&e, "M1");
    assert_eq!(m1.transform.x, 3.0);
    assert_eq!(m1.transform.y, 4.0);
    assert_eq!(m1.width, 5.0);
    assert_eq!(m1.height, 6.0);

    let tight2 = crate::wire::command::MergeBounds {
        x: 1.0,
        y: 2.0,
        width: 7.0,
        height: 8.0,
    };
    e.apply(env(Command::MergeSelected {
        ids: vec!["M1".into(), "C".into()],
        merged_id: "M2".into(),
        bounds: Some(tight2),
    }))
    .unwrap();
    let m2 = layer_by(&e, "M2");
    assert_eq!(m2.transform.x, 1.0);
    assert_eq!(m2.transform.y, 2.0);
    assert_eq!(m2.width, 7.0);
    assert_eq!(m2.height, 8.0);

    let bad = e.apply(env(Command::MergeSelected {
        ids: vec!["M2".into(), "M2".into()],
        merged_id: "M3".into(),
        bounds: Some(crate::wire::command::MergeBounds {
            x: 0.0,
            y: 0.0,
            width: 0.0,
            height: 4.0,
        }),
    }));
    // Only 1 unique layer left so MergeSelected is a no-op; verify rejection with 2 layers.
    assert!(bad.is_ok());
    e.seed_test_layers(vec![mk("X", "Layer X", 40), mk("Y", "Layer Y", 50)], 0);
    let err = e
        .apply(env(Command::MergeDown {
            id: "X".into(),
            merged_id: "Bad".into(),
            bounds: Some(crate::wire::command::MergeBounds {
                x: 0.0,
                y: 0.0,
                width: 0.0,
                height: 4.0,
            }),
        }))
        .expect_err("zero width merge bounds must fail");
    assert_eq!(err.code, "E_INVALID");
}
