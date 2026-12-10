// Metadata-arm unit tests: the 6 new Command variants + the TransformLayer
// flip extension. Each arm mutates the engine LayerSet via COW and projects the
// changed field onto the render layer so the delta/shadow carry it. The last test
// is the shadow-reconcile spot check (one representative is enough; the merge
// logic is shared across all extended fields).
use crate::document::content::{
    BasicAdjustment, BlendMode, LayerType, PtzDocumentContent, PtzLayer, ShapeFill, ShapeFillKind,
    ShapeKind, ShapeParams, ShapeStroke, TextAlign, TextBoxMode, TextData, TextFontStyle,
    TextStroke, Transform2D,
};
use crate::document::layer::{LayerChange, LayerMeta};
use crate::engine::DocumentCore;
use crate::wire::command::*;

pub(crate) fn env(cmd: Command) -> CommandEnvelope {
    CommandEnvelope {
        contract_version: CONTRACT_VERSION,
        expected_version: None,
        command: cmd,
    }
}

pub(crate) fn layer() -> LayerMeta {
    LayerMeta {
        id: "L1".into(),
        name: "A".into(),
        visible: true,
        opacity: 1.0,
        resource_id: 1,
        x: 0.0,
        y: 0.0,
        scale_x: 1.0,
        scale_y: 1.0,
        rotation: 0.0,
        dirty_rect: None,
        ..Default::default()
    }
}

fn engine() -> DocumentCore {
    let mut e = DocumentCore::new();
    e.seed_layers(vec![layer()], 0);
    e
}

fn find(e: &DocumentCore, id: &str) -> LayerMeta {
    e.snapshot()
        .layers
        .into_iter()
        .find(|l| l.id == id)
        .expect("layer present in snapshot")
}

#[test]
fn set_visible_applies_and_preserves_other_fields() {
    let mut e = engine();
    e.apply(env(Command::SetVisible {
        id: "L1".into(),
        visible: false,
    }))
    .unwrap();
    let l = find(&e, "L1");
    assert!(!l.visible);
    // untouched fields unchanged
    assert_eq!(l.opacity, 1.0);
    assert_eq!(l.rotation, 0.0);
    assert_eq!(l.blend_mode, None);
}

#[test]
fn set_locked_base_maps_to_locked_field() {
    let mut e = engine();
    e.apply(env(Command::SetLocked {
        id: "L1".into(),
        kind: LockKind::Base,
        locked: true,
    }))
    .unwrap();
    let l = find(&e, "L1");
    assert_eq!(l.locked, Some(true));
    // the other lock fields stay unset
    assert_eq!(l.lock_position, None);
    assert_eq!(l.lock_rotation, None);
}

#[test]
fn set_locked_transparency_maps_to_named_field() {
    let mut e = engine();
    e.apply(env(Command::SetLocked {
        id: "L1".into(),
        kind: LockKind::Transparency,
        locked: true,
    }))
    .unwrap();
    let l = find(&e, "L1");
    assert_eq!(l.lock_transparency, Some(true));
    assert_eq!(l.locked, None);
}

#[test]
fn partial_lock_undo_clears_the_shadow_value() {
    // The host projects the layer panel from the shadow, so an undo that lands
    // on the pre-toggle (unlocked) side must clear the shadow too - a shadow
    // that keeps Some(true) reports a lock the engine no longer holds and
    // would save it.
    let mut e = DocumentCore::new();
    e.seed_ptz(canonical_doc());
    e.seed_layers(vec![layer()], 0);
    let shadow_lock = |e: &DocumentCore| {
        e.ptz_content()
            .expect("shadow seeded")
            .layers
            .iter()
            .find(|l| l.id == "L1")
            .expect("layer in shadow")
            .lock_transparency
    };
    e.apply(env(Command::SetLocked {
        id: "L1".into(),
        kind: LockKind::Transparency,
        locked: true,
    }))
    .unwrap();
    assert_eq!(shadow_lock(&e), Some(true));
    e.apply(env(Command::Undo)).unwrap();
    assert_eq!(find(&e, "L1").lock_transparency, Some(false));
    assert_eq!(
        shadow_lock(&e),
        Some(false),
        "undo must clear the shadow's partial lock"
    );
}

#[test]
fn rename_changes_only_name() {
    let mut e = engine();
    e.apply(env(Command::Rename {
        id: "L1".into(),
        name: "Renamed".into(),
    }))
    .unwrap();
    let l = find(&e, "L1");
    assert_eq!(l.name, "Renamed");
    assert!(l.visible);
    assert_eq!(l.opacity, 1.0);
}

#[test]
fn reorder_moves_layer_to_clamped_target_index() {
    let mut e = DocumentCore::new();
    e.seed_layers(
        vec![
            LayerMeta {
                id: "L1".into(),
                name: "A".into(),
                visible: true,
                opacity: 1.0,
                resource_id: 1,
                x: 0.0,
                y: 0.0,
                scale_x: 1.0,
                scale_y: 1.0,
                rotation: 0.0,
                dirty_rect: None,
                ..Default::default()
            },
            LayerMeta {
                id: "L2".into(),
                name: "B".into(),
                visible: true,
                opacity: 1.0,
                resource_id: 2,
                x: 0.0,
                y: 0.0,
                scale_x: 1.0,
                scale_y: 1.0,
                rotation: 0.0,
                dirty_rect: None,
                ..Default::default()
            },
        ],
        0,
    );
    // move L1 (index 0) to index 1
    let res = e
        .apply(env(Command::Reorder {
            id: "L1".into(),
            to: 1,
        }))
        .unwrap();
    let snap = e.snapshot();
    let ids: Vec<&str> = snap.layers.iter().map(|l| l.id.as_str()).collect();
    assert_eq!(ids, vec!["L2", "L1"], "L1 must move after L2");
    // The delta must carry every layer (not just the moved one) as an Upsert in
    // engine order, so the host reconciles the new stacking from one delta.
    let changes = res.delta.changes;
    assert_eq!(changes.len(), 2, "delta must upsert every layer");
    let order: Vec<&str> = changes
        .iter()
        .map(|c| match c {
            LayerChange::Upsert { layer } => layer.id.as_str(),
            _ => panic!("reorder delta must contain only upserts"),
        })
        .collect();
    assert_eq!(
        order,
        vec!["L2", "L1"],
        "delta order must follow engine order"
    );
}

#[test]
fn reorder_rejects_out_of_range_target_index_with_e_invalid() {
    let mut e = DocumentCore::new();
    e.seed_layers(
        vec![
            LayerMeta {
                id: "L1".into(),
                name: "A".into(),
                visible: true,
                opacity: 1.0,
                resource_id: 1,
                x: 0.0,
                y: 0.0,
                scale_x: 1.0,
                scale_y: 1.0,
                rotation: 0.0,
                dirty_rect: None,
                ..Default::default()
            },
            LayerMeta {
                id: "L2".into(),
                name: "B".into(),
                visible: true,
                opacity: 1.0,
                resource_id: 2,
                x: 0.0,
                y: 0.0,
                scale_x: 1.0,
                scale_y: 1.0,
                rotation: 0.0,
                dirty_rect: None,
                ..Default::default()
            },
        ],
        0,
    );
    let before_version = e.version;
    let before = e.snapshot();
    // to == len (2) is out of range; must reject before mutating state.
    let res = e.apply(env(Command::Reorder {
        id: "L1".into(),
        to: 2,
    }));
    assert!(res.is_err(), "out-of-range reorder target must be rejected");
    assert_eq!(res.unwrap_err().code, "E_INVALID");
    // State and document version (DV) must be unchanged.
    assert_eq!(e.snapshot(), before, "reorder must not mutate on rejection");
    assert_eq!(
        e.version, before_version,
        "reorder must not bump DV on rejection"
    );
}

// Pure-reorder undo/redo delta shape pins moved to document/tests/reorder_history.rs.

#[test]
fn set_background_flag_sets_flag_and_locks_position_rotation() {
    let mut e = engine();
    e.apply(env(Command::SetBackgroundFlag { id: "L1".into() }))
        .unwrap();
    let l = find(&e, "L1");
    assert_eq!(l.is_background, Some(true));
    assert_eq!(l.lock_position, Some(true));
    assert_eq!(l.lock_rotation, Some(true));
}

#[test]
fn rename_converts_the_background_layer_to_a_normal_layer() {
    let mut e = engine();
    e.apply(env(Command::SetBackgroundFlag { id: "L1".into() }))
        .unwrap();
    e.apply(env(Command::Rename {
        id: "L1".into(),
        name: "Renamed".into(),
    }))
    .unwrap();
    let l = find(&e, "L1");
    assert_eq!(l.name, "Renamed");
    assert_eq!(l.is_background, Some(false));
    assert_eq!(l.lock_position, Some(false));
    assert_eq!(l.lock_rotation, Some(false));
}

#[test]
fn metadata_history_is_bounded_by_max_entries() {
    let mut e = engine();
    let cap = e.max_entries;
    for index in 0..cap + 5 {
        e.apply(env(Command::Rename {
            id: "L1".into(),
            name: format!("Layer {index}"),
        }))
        .unwrap();
    }
    let query = e.history_query();
    assert_eq!(query.entries.len(), cap);
    assert_eq!(query.cursor as usize, cap);
    assert!(query.entries[0].seq > 1, "the oldest entries are evicted");
}

#[test]
fn set_blend_mode_sets_field() {
    let mut e = engine();
    e.apply(env(Command::SetBlendMode {
        id: "L1".into(),
        mode: BlendMode::Multiply,
    }))
    .unwrap();
    let l = find(&e, "L1");
    assert_eq!(l.blend_mode, Some(BlendMode::Multiply));
}

#[test]
fn transform_layer_flip_projects_onto_render_layer() {
    let mut e = engine();
    e.apply(env(Command::TransformLayer {
        id: "L1".into(),
        transform: TransformPatch {
            x: 0.0,
            y: 0.0,
            scale_x: 1.0,
            scale_y: 1.0,
            rotation: 0.0,
            flip_h: Some(true),
            flip_v: Some(false),
        },
    }))
    .unwrap();
    let l = find(&e, "L1");
    assert_eq!(l.flip_h, Some(true));
    assert_eq!(l.flip_v, Some(false));
}

#[test]
fn transform_layer_refuses_locked_fields() {
    // RED before fix: TransformLayer wrote x/y/rotation on locked layers and
    // reported the requested transform as applied. GREEN: the base lock
    // blocks every field, the position lock blocks x/y only (scale stays
    // available, as in the editor), and the rotation lock blocks rotation.
    let patch = |x: f64, rotation: f64, scale_x: f64| TransformPatch {
        x,
        y: 0.0,
        scale_x,
        scale_y: 1.0,
        rotation,
        flip_h: None,
        flip_v: None,
    };
    let mut e = engine();
    e.apply(env(Command::SetLayersLocked {
        ids: vec!["L1".to_owned()],
        kind: LockKind::Position,
        locked: true,
    }))
    .unwrap();
    let before = e.snapshot();
    let rejected = e.apply(env(Command::TransformLayer {
        id: "L1".into(),
        transform: patch(5.0, 0.0, 1.0),
    }));
    assert_eq!(rejected.unwrap_err().code, "E_INVALID");
    assert_eq!(e.snapshot(), before, "a refused transform must not mutate");
    // Scale is not position: still allowed under the position lock.
    e.apply(env(Command::TransformLayer {
        id: "L1".into(),
        transform: patch(0.0, 0.0, 2.0),
    }))
    .unwrap();
    assert_eq!(find(&e, "L1").scale_x, 2.0);
    e.apply(env(Command::SetLayersLocked {
        ids: vec!["L1".to_owned()],
        kind: LockKind::Rotation,
        locked: true,
    }))
    .unwrap();
    let rejected = e.apply(env(Command::TransformLayer {
        id: "L1".into(),
        transform: patch(0.0, 45.0, 2.0),
    }));
    assert_eq!(rejected.unwrap_err().code, "E_INVALID");
    assert_eq!(find(&e, "L1").rotation, 0.0);
}

#[test]
fn unknown_id_is_noop_for_metadata_arms() {
    // Mirrors DeleteLayer: a missing id is a silent no-op (no error).
    let mut e = engine();
    let before = e.snapshot().layers.len();
    for cmd in [
        Command::SetVisible {
            id: "nope".into(),
            visible: false,
        },
        Command::SetLocked {
            id: "nope".into(),
            kind: LockKind::Base,
            locked: true,
        },
        Command::Rename {
            id: "nope".into(),
            name: "x".into(),
        },
        Command::Reorder {
            id: "nope".into(),
            to: 0,
        },
        Command::SetBackgroundFlag { id: "nope".into() },
        Command::SetBlendMode {
            id: "nope".into(),
            mode: BlendMode::Multiply,
        },
    ] {
        e.apply(env(cmd))
            .expect("unknown id is a no-op, not an error");
    }
    // No layer added/removed; the seeded layer is untouched.
    assert_eq!(e.snapshot().layers.len(), before);
    assert!(find(&e, "L1").visible);
}

#[test]
fn add_layer_rejects_empty_id_with_e_invalid() {
    let mut e = DocumentCore::new();
    let res = e.apply(env(Command::AddLayer {
        id: "".into(),
        name: "x".into(),
        width: 10.0,
        height: 10.0,
        index: 0,
        x: None,
        y: None,
        layer_type: None,
        shape_params: None,
        text_data: None,
    }));
    assert!(res.is_err());
    assert_eq!(res.unwrap_err().code, "E_INVALID");
}

#[test]
fn add_layer_rejects_duplicate_id_with_e_invalid() {
    let mut e = engine();
    let res = e.apply(env(Command::AddLayer {
        id: "L1".into(), // already present from seed
        name: "dup".into(),
        width: 10.0,
        height: 10.0,
        index: 0,
        x: None,
        y: None,
        layer_type: None,
        shape_params: None,
        text_data: None,
    }));
    assert!(res.is_err());
    assert_eq!(res.unwrap_err().code, "E_INVALID");
}

// Shadow-reconcile spot check (D6 dependency): an extended Some field on the
// render layer must be merged onto the canonical shadow, so a future native-read
// path sees the metadata the arm set.
fn canonical_doc() -> PtzDocumentContent {
    PtzDocumentContent {
        id: "doc".into(),
        name: "n".into(),
        width: 10.0,
        height: 10.0,
        layers: vec![PtzLayer {
            id: "L1".into(),
            name: "A".into(),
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
            resource_id: Some(1),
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
        }],
        selection: None,
    }
}

#[test]
fn shadow_reconcile_picks_up_extended_field_from_arm() {
    let mut e = DocumentCore::new();
    e.seed_ptz(canonical_doc());
    e.seed_layers(vec![layer()], 0);
    e.apply(env(Command::SetBlendMode {
        id: "L1".into(),
        mode: BlendMode::Multiply,
    }))
    .unwrap();
    let c = e.ptz_content().expect("shadow seeded");
    let layer = c
        .layers
        .iter()
        .find(|l| l.id == "L1")
        .expect("layer in shadow");
    assert_eq!(layer.blend_mode, BlendMode::Multiply);
}

// Second engine layer (id "L2") for the reorder-ordering shadow check.
fn layer_two() -> LayerMeta {
    let mut l = layer();
    l.id = "L2".into();
    l.name = "B".into();
    l.resource_id = 2;
    l
}

// Two-layer canonical shadow (L1 + L2) for the reorder-ordering check.
fn canonical_doc_two() -> PtzDocumentContent {
    let mut doc = canonical_doc();
    let mut l2 = doc.layers[0].clone();
    l2.id = "L2".into();
    l2.name = "B".into();
    doc.layers.push(l2);
    doc
}

#[test]
fn shadow_reconcile_follows_engine_order_after_reorder() {
    let mut e = DocumentCore::new();
    e.seed_ptz(canonical_doc_two());
    e.seed_layers(vec![layer(), layer_two()], 0);
    // Move L1 (index 0) after L2 (index 1): engine order becomes [L2, L1].
    e.apply(env(Command::Reorder {
        id: "L1".into(),
        to: 1,
    }))
    .unwrap();
    let c = e.ptz_content().expect("shadow seeded");
    let ids: Vec<&str> = c.layers.iter().map(|l| l.id.as_str()).collect();
    assert_eq!(
        ids,
        vec!["L2", "L1"],
        "canonical layer order must follow engine order after reorder"
    );
}

// typed-add / SetLayerParams / SetAdjustment arms

pub(crate) fn shape_params() -> ShapeParams {
    ShapeParams {
        kind: ShapeKind::Star,
        width: 120.0,
        height: 80.0,
        radius: 6.0,
        fill: ShapeFill {
            gradient: None,
            kind: ShapeFillKind::Solid,
            color: "#E15A17".into(),
        },
        stroke: ShapeStroke {
            enabled: true,
            color: "#000000".into(),
            width: 2.0,
        },
        arrow_head: false,
    }
}

pub(crate) fn text_data() -> TextData {
    TextData {
        content: "Hi".into(),
        font_family: "Arial".into(),
        font_size: 32.0,
        font_weight: 400.0,
        font_style: TextFontStyle::Normal,
        color: "#000000".into(),
        align: TextAlign::Left,
        line_height: 1.2,
        letter_spacing: 0.0,
        box_mode: TextBoxMode::Point,
        box_width: 0.0,
        box_height: 0.0,
        stroke: TextStroke {
            width: 0.0,
            color: "#000000".into(),
            align: None,
        },
        underline: Some(false),
        strikethrough: Some(false),
        uppercase: Some(false),
    }
}

#[test]
fn add_layer_typed_shape_projects_type_and_params() {
    let mut e = DocumentCore::new();
    e.apply(env(Command::AddLayer {
        id: "S".into(),
        name: "Star".into(),
        width: 120.0,
        height: 80.0,
        index: 0,
        x: None,
        y: None,
        layer_type: Some(LayerType::Shape),
        shape_params: Some(shape_params()),
        text_data: None,
    }))
    .unwrap();
    let l = find(&e, "S");
    assert_eq!(l.layer_type, Some(LayerType::Shape));
    assert_eq!(l.shape_params, Some(shape_params()));
    // A created shape layer takes the defaults this app stores: blend Normal,
    // visible, opacity 1.0.
    assert_eq!(l.blend_mode, Some(BlendMode::Normal));
    assert!(l.visible);
    assert_eq!(l.opacity, 1.0);
    assert!(l.text_data.is_none());
}

#[test]
fn add_layer_typed_text_projects_type_and_text_data() {
    let mut e = DocumentCore::new();
    e.apply(env(Command::AddLayer {
        id: "T".into(),
        name: "Text".into(),
        width: 100.0,
        height: 20.0,
        index: 0,
        x: None,
        y: None,
        layer_type: Some(LayerType::Text),
        shape_params: None,
        text_data: Some(text_data()),
    }))
    .unwrap();
    let l = find(&e, "T");
    assert_eq!(l.layer_type, Some(LayerType::Text));
    assert_eq!(l.text_data, Some(text_data()));
    assert!(l.shape_params.is_none());
}

#[test]
fn add_layer_without_type_stays_raster_backward_compatible() {
    // A v2 envelope missing the optional typed fields must still produce a raster
    // layer so existing envelopes keep working.
    let mut e = DocumentCore::new();
    e.apply(env(Command::AddLayer {
        id: "R".into(),
        name: "R".into(),
        width: 10.0,
        height: 10.0,
        index: 0,
        x: None,
        y: None,
        layer_type: None,
        shape_params: None,
        text_data: None,
    }))
    .unwrap();
    let l = find(&e, "R");
    assert_eq!(l.layer_type, Some(LayerType::Raster));
    assert_eq!(l.blend_mode, Some(BlendMode::Normal));
    assert!(l.shape_params.is_none());
    assert!(l.text_data.is_none());
}

#[test]
fn set_layer_params_sets_shape_params_only() {
    let mut e = engine();
    e.apply(env(Command::SetLayerParams {
        id: "L1".into(),
        shape_params: Some(shape_params()),
        text_data: None,
    }))
    .unwrap();
    let l = find(&e, "L1");
    assert_eq!(l.shape_params, Some(shape_params()));
    assert!(l.text_data.is_none());
}

#[test]
fn set_layer_params_sets_text_data_only() {
    let mut e = engine();
    e.apply(env(Command::SetLayerParams {
        id: "L1".into(),
        shape_params: None,
        text_data: Some(text_data()),
    }))
    .unwrap();
    let l = find(&e, "L1");
    assert_eq!(l.text_data, Some(text_data()));
    assert!(l.shape_params.is_none());
}

#[test]
fn set_layer_params_both_none_rejects_with_e_invalid() {
    let mut e = engine();
    let before = e.snapshot();
    let res = e.apply(env(Command::SetLayerParams {
        id: "L1".into(),
        shape_params: None,
        text_data: None,
    }));
    assert!(res.is_err(), "both-None params must be rejected");
    assert_eq!(res.unwrap_err().code, "E_INVALID");
    // No mutation, no DV bump, no history entry.
    assert_eq!(e.snapshot(), before);
}

#[test]
fn set_layer_params_refuses_oversized_nonempty_text() {
    // RED before fix: an oversized empty text layer loads (the compositor
    // skips glyph rasterization), but editing it to nonempty content at
    // the same size saved a layer that then failed the seed check on
    // reopen. GREEN: the transition is refused before mutation, while
    // oversized EMPTY text stays editable.
    let mut e = engine();
    let before = e.snapshot();
    let mut oversized = text_data();
    oversized.font_size = 8192.0;
    let res = e.apply(env(Command::SetLayerParams {
        id: "L1".into(),
        shape_params: None,
        text_data: Some(oversized),
    }));
    assert_eq!(res.unwrap_err().code, "E_INVALID");
    assert_eq!(e.snapshot(), before, "the refusal mutates nothing");

    let mut empty = text_data();
    empty.font_size = 8192.0;
    empty.content = String::new();
    e.apply(env(Command::SetLayerParams {
        id: "L1".into(),
        shape_params: None,
        text_data: Some(empty),
    }))
    .expect("oversized empty text stays editable");
}

#[test]
fn set_layer_params_unknown_id_is_noop() {
    let mut e = engine();
    let before = e.snapshot().layers.clone();
    e.apply(env(Command::SetLayerParams {
        id: "ghost".into(),
        shape_params: Some(shape_params()),
        text_data: None,
    }))
    .expect("unknown id is a silent no-op");
    // The layer set is untouched (mirrors DeleteLayer: unknown id is a no-op).
    // The document version still bumps (apply() walks the same path), so compare
    // layers, not the whole snapshot.
    assert_eq!(e.snapshot().layers, before);
}

#[test]
fn set_adjustment_sets_adjustment_and_derives_has_adjustments() {
    let mut e = engine();
    e.apply(env(Command::SetAdjustment {
        id: "L1".into(),
        adjustment: Some(BasicAdjustment {
            brightness: 10.0,
            contrast: 0.0,
            saturation: 0.0,
        }),
    }))
    .unwrap();
    let l = find(&e, "L1");
    assert_eq!(
        l.basic_adjustment,
        Some(BasicAdjustment {
            brightness: 10.0,
            contrast: 0.0,
            saturation: 0.0,
        })
    );
    // has_adjustments is exact: true only when a channel is non-zero.
    assert_eq!(l.has_adjustments, Some(true));
}

#[test]
fn set_adjustment_all_zero_derives_has_adjustments_false() {
    let mut e = engine();
    e.apply(env(Command::SetAdjustment {
        id: "L1".into(),
        adjustment: Some(BasicAdjustment {
            brightness: 0.0,
            contrast: 0.0,
            saturation: 0.0,
        }),
    }))
    .unwrap();
    let l = find(&e, "L1");
    assert_eq!(
        l.basic_adjustment,
        Some(BasicAdjustment {
            brightness: 0.0,
            contrast: 0.0,
            saturation: 0.0,
        })
    );
    assert_eq!(l.has_adjustments, Some(false));
}

#[test]
fn set_adjustment_clamps_channels_to_range() {
    let mut e = engine();
    e.apply(env(Command::SetAdjustment {
        id: "L1".into(),
        adjustment: Some(BasicAdjustment {
            brightness: 500.0,
            contrast: -500.0,
            saturation: 50.0,
        }),
    }))
    .unwrap();
    let l = find(&e, "L1");
    assert_eq!(
        l.basic_adjustment,
        Some(BasicAdjustment {
            brightness: 100.0,
            contrast: -100.0,
            saturation: 50.0,
        })
    );
}

#[test]
fn set_adjustment_none_clears_and_sets_has_adjustments_false() {
    let mut e = engine();
    e.apply(env(Command::SetAdjustment {
        id: "L1".into(),
        adjustment: Some(BasicAdjustment {
            brightness: 10.0,
            contrast: 0.0,
            saturation: 0.0,
        }),
    }))
    .unwrap();
    e.apply(env(Command::SetAdjustment {
        id: "L1".into(),
        adjustment: None,
    }))
    .unwrap();
    let l = find(&e, "L1");
    assert!(
        l.basic_adjustment.is_none(),
        "None must clear basicAdjustment"
    );
    assert_eq!(l.has_adjustments, Some(false));
}

#[test]
fn set_adjustment_unknown_id_is_noop() {
    let mut e = engine();
    let before = e.snapshot().layers.clone();
    e.apply(env(Command::SetAdjustment {
        id: "ghost".into(),
        adjustment: Some(BasicAdjustment {
            brightness: 5.0,
            contrast: 0.0,
            saturation: 0.0,
        }),
    }))
    .expect("unknown id is a silent no-op");
    assert_eq!(e.snapshot().layers, before);
}

#[test]
fn shadow_reconcile_picks_up_typed_params_from_set_layer_params() {
    // D6 dependency: a SetLayerParams Some on the render layer must merge onto the
    // canonical shadow (Some takes), so a future native-read path sees the params.
    let mut e = DocumentCore::new();
    e.seed_ptz(canonical_doc());
    e.seed_layers(vec![layer()], 0);
    e.apply(env(Command::SetLayerParams {
        id: "L1".into(),
        shape_params: Some(shape_params()),
        text_data: None,
    }))
    .unwrap();
    let c = e.ptz_content().expect("shadow seeded");
    let cl = c
        .layers
        .iter()
        .find(|l| l.id == "L1")
        .expect("layer in shadow");
    assert_eq!(cl.shape_params, Some(shape_params()));
}

#[test]
fn two_adjustments_undo_in_order_to_the_original() {
    let mut e = engine();
    for brightness in [5.0, 10.0] {
        e.apply(env(Command::SetAdjustment {
            id: "L1".into(),
            adjustment: Some(BasicAdjustment {
                brightness,
                contrast: 0.0,
                saturation: 0.0,
            }),
        }))
        .unwrap();
    }
    assert_eq!(
        find(&e, "L1").basic_adjustment.map(|a| a.brightness),
        Some(10.0)
    );
    e.apply(env(Command::Undo)).unwrap();
    assert_eq!(
        find(&e, "L1").basic_adjustment.map(|a| a.brightness),
        Some(5.0),
        "first undo steps back to the previous adjustment"
    );
    e.apply(env(Command::Undo)).unwrap();
    assert_eq!(
        find(&e, "L1").basic_adjustment,
        None,
        "second undo restores no adjustment"
    );
}
