// Replica bridge tests: the persisted-content replica reconciled against the
// live engine layer set. These drive the real `DocumentCore` (the replica is
// owned by the engine), so they need the whole engine surface.
use crate::document::content::*;
use crate::document::layer::LayerMeta;
use crate::engine::DocumentCore;
use crate::wire::command::*;

// --- fixtures: three fully-distinct layers, overlap fields aligned between
// the PtzLayer (seeded doc) and the matching LayerMeta (seeded set) ---

fn canon_layer(i: usize) -> PtzLayer {
    let f = i as f64;
    PtzLayer {
        id: format!("L{}", i),
        name: format!("Name{}", i),
        layer_type: match i {
            1 => LayerType::Raster,
            2 => LayerType::Shape,
            _ => LayerType::Text,
        },
        visible: i % 2 == 1,
        opacity: 0.1 * f,
        locked: i.is_multiple_of(2),
        is_background: Some(i == 1),
        lock_transparency: Some(i == 2),
        lock_position: Some(i == 3),
        lock_rotation: Some(i == 1),
        has_adjustments: Some(i == 2),
        basic_adjustment: Some(BasicAdjustment {
            brightness: f,
            contrast: f + 1.0,
            saturation: f + 2.0,
        }),
        resource_id: Some(i as u32 * 10),
        blend_mode: match i {
            1 => BlendMode::Normal,
            2 => BlendMode::Multiply,
            _ => BlendMode::Overlay,
        },
        transform: Transform2D {
            x: f * 10.0,
            y: f * 20.0,
            scale_x: f,
            scale_y: f + 0.5,
            rotation: f * 5.0,
            flip_h: i == 2,
            flip_v: i == 3,
        },
        width: f * 100.0,
        height: f * 200.0,
        shape_params: if i == 2 {
            Some(ShapeParams {
                kind: ShapeKind::Star,
                width: f * 30.0,
                height: f * 40.0,
                radius: f,
                fill: ShapeFill {
                    gradient: None,
                    kind: ShapeFillKind::Solid,
                    color: format!("#{:02X}0000", i * 10),
                },
                stroke: ShapeStroke {
                    enabled: i == 2,
                    color: "#000000".to_string(),
                    width: f,
                },
                arrow_head: i == 2,
            })
        } else {
            None
        },
        text_data: if i == 3 {
            Some(TextData {
                content: format!("T{}", i),
                font_family: "Arial".to_string(),
                font_size: f * 10.0,
                font_weight: f * 100.0,
                font_style: TextFontStyle::Normal,
                color: "#123456".to_string(),
                align: TextAlign::Right,
                line_height: f,
                letter_spacing: f,
                box_mode: TextBoxMode::Point,
                box_width: f,
                box_height: f,
                stroke: TextStroke {
                    width: f,
                    color: "#654321".to_string(),
                    align: Some(TextStrokeAlign::Inside),
                },
                underline: Some(i == 3),
                strikethrough: Some(i != 3),
                uppercase: Some(i == 3),
            })
        } else {
            None
        },
    }
}

fn render_layer(i: usize) -> LayerMeta {
    let c = canon_layer(i);
    LayerMeta {
        id: c.id.clone(),
        name: c.name.clone(),
        visible: c.visible,
        opacity: c.opacity,
        resource_id: c.resource_id.unwrap_or(0),
        x: c.transform.x,
        y: c.transform.y,
        scale_x: c.transform.scale_x,
        scale_y: c.transform.scale_y,
        rotation: c.transform.rotation,
        dirty_rect: None,
        ..Default::default()
    }
}

fn doc_3() -> PtzDocumentContent {
    PtzDocumentContent {
        id: "doc-1".to_string(),
        name: "D".to_string(),
        width: 800.0,
        height: 600.0,
        layers: vec![canon_layer(1), canon_layer(2), canon_layer(3)],
        selection: None,
    }
}

fn seeded_engine() -> DocumentCore {
    let mut e = DocumentCore::new();
    e.seed_layers(vec![render_layer(1), render_layer(2), render_layer(3)], 0);
    e.seed_ptz(doc_3());
    e
}

#[test]
fn seeded_selection_inverts_instead_of_selecting_all() {
    // RED before fix: seed_ptz loaded the selection into the replica
    // only, so InvertSelection read the empty engine field and selected
    // the whole canvas. GREEN: the engine selection seeds from the push.
    let mut doc = doc_3();
    doc.width = 64.0;
    doc.height = 64.0;
    doc.selection = Some(SelectionState {
        x: 5.0,
        y: 6.0,
        width: 10.0,
        height: 10.0,
        angle: 0.0,
        shape: None,
        inverted: None,
    });
    let mut e = DocumentCore::new();
    e.seed_layers(vec![render_layer(1), render_layer(2), render_layer(3)], 0);
    e.seed_ptz(doc);
    e.apply(env(Command::InvertSelection)).unwrap();
    let selection = e
        .ptz_content()
        .and_then(|content| content.selection.clone())
        .expect("selection present");
    assert_eq!(selection.inverted, Some(true));
    assert_eq!(
        (selection.x, selection.y, selection.width, selection.height),
        (5.0, 6.0, 10.0, 10.0),
        "the saved rectangle inverts in place"
    );
}

fn env(cmd: Command) -> CommandEnvelope {
    CommandEnvelope {
        contract_version: CONTRACT_VERSION,
        expected_version: None,
        command: cmd,
    }
}

fn env_ev(cmd: Command, ev: u64) -> CommandEnvelope {
    CommandEnvelope {
        contract_version: CONTRACT_VERSION,
        expected_version: Some(ev),
        command: cmd,
    }
}

#[test]
fn set_opacity_updates_shadow_opacity_keeps_canonical_fields() {
    let mut e = seeded_engine();
    e.apply(env(Command::SetOpacity {
        id: "L2".to_string(),
        opacity: 0.33,
    }))
    .unwrap();
    let l2 = e
        .ptz_content()
        .unwrap()
        .layers
        .iter()
        .find(|l| l.id == "L2")
        .expect("present");
    assert!(
        (l2.opacity - 0.33).abs() < 1e-9,
        "opacity comes from engine"
    );
    let seed = canon_layer(2);
    assert_eq!(l2.layer_type, seed.layer_type);
    assert_eq!(l2.locked, seed.locked);
    assert_eq!(l2.is_background, seed.is_background);
    assert_eq!(l2.lock_transparency, seed.lock_transparency);
    assert_eq!(l2.lock_position, seed.lock_position);
    assert_eq!(l2.lock_rotation, seed.lock_rotation);
    assert_eq!(l2.has_adjustments, seed.has_adjustments);
    assert_eq!(l2.basic_adjustment, seed.basic_adjustment);
    assert_eq!(l2.blend_mode, seed.blend_mode);
    assert_eq!(l2.transform.flip_h, seed.transform.flip_h);
    assert_eq!(l2.transform.flip_v, seed.transform.flip_v);
    assert_eq!(l2.width, seed.width);
    assert_eq!(l2.height, seed.height);
    assert_eq!(l2.shape_params, seed.shape_params);
    assert_eq!(l2.text_data, seed.text_data);
    assert_eq!(l2.id, "L2");
    assert_eq!(l2.visible, seed.visible);
}

#[test]
fn transform_layer_updates_transform_keeps_other_fields() {
    let mut e = seeded_engine();
    // The seed locks L1's rotation; clear the locks so this test exercises
    // the transform write itself, not the lock refusal (covered in
    // commands::transform_layer_refuses_locked_fields).
    for kind in [LockKind::Base, LockKind::Position, LockKind::Rotation] {
        e.apply(env(Command::SetLayersLocked {
            ids: vec!["L1".to_owned()],
            kind,
            locked: false,
        }))
        .unwrap();
    }
    e.apply(env(Command::TransformLayer {
        id: "L1".to_string(),
        transform: TransformPatch {
            x: 5.0,
            y: 6.0,
            scale_x: 2.0,
            scale_y: 3.0,
            rotation: 9.0,
            flip_h: None,
            flip_v: None,
        },
    }))
    .unwrap();
    let l1 = e
        .ptz_content()
        .unwrap()
        .layers
        .iter()
        .find(|l| l.id == "L1")
        .unwrap();
    assert_eq!(l1.transform.x, 5.0);
    assert_eq!(l1.transform.y, 6.0);
    assert_eq!(l1.transform.scale_x, 2.0);
    assert_eq!(l1.transform.scale_y, 3.0);
    assert_eq!(l1.transform.rotation, 9.0);
    let seed = canon_layer(1);
    assert_eq!(l1.transform.flip_h, seed.transform.flip_h);
    assert_eq!(l1.transform.flip_v, seed.transform.flip_v);
    assert_eq!(l1.resource_id, seed.resource_id);
    assert_eq!(l1.blend_mode, seed.blend_mode);
    assert_eq!(l1.width, seed.width);
    assert_eq!(l1.height, seed.height);
    assert_eq!(l1.layer_type, seed.layer_type);
    assert_eq!(l1.shape_params, seed.shape_params);
    assert_eq!(l1.text_data, seed.text_data);
}

#[test]
fn delete_layer_drops_from_shadow_and_tombstones() {
    let mut e = seeded_engine();
    e.apply(env(Command::DeleteLayer {
        id: "L2".to_string(),
    }))
    .unwrap();
    let shadow = e.ptz_content().unwrap();
    assert!(shadow.layers.iter().all(|l| l.id != "L2"), "L2 removed");
    assert!(shadow.layers.iter().any(|l| l.id == "L1"));
    assert!(shadow.layers.iter().any(|l| l.id == "L3"));
    let tomb = e
        .replica_mut()
        .unwrap()
        .removed
        .get("L2")
        .expect("tombstoned");
    assert_eq!(tomb, &canon_layer(2));
}

#[test]
fn undo_restores_deleted_layer_at_original_position() {
    let mut e = seeded_engine();
    e.apply(env(Command::DeleteLayer {
        id: "L2".to_string(),
    }))
    .unwrap();
    // Delete must drop L2 from the shadow AND tombstone it before the undo restores.
    let after_delete = e.ptz_content().unwrap();
    assert_eq!(
        after_delete.layers.len(),
        2,
        "L2 removed from shadow on delete"
    );
    assert!(
        after_delete.layers.iter().all(|l| l.id != "L2"),
        "L2 absent from shadow after delete"
    );
    assert!(
        e.replica_mut().unwrap().removed.contains_key("L2"),
        "L2 tombstoned on delete"
    );
    e.apply(env(Command::Undo)).unwrap();
    let shadow = e.ptz_content().unwrap();
    assert_eq!(shadow.layers.len(), 3, "restored");
    assert_eq!(shadow.layers[0].id, "L1");
    assert_eq!(shadow.layers[1].id, "L2", "original position");
    assert_eq!(shadow.layers[2].id, "L3");
    assert_eq!(
        shadow.layers[1],
        canon_layer(2),
        "all fields intact via tombstone"
    );
    assert!(
        e.replica_mut().unwrap().removed.is_empty(),
        "tombstone consumed on restore"
    );
}

#[test]
fn redo_removes_restored_layer_again() {
    let mut e = seeded_engine();
    e.apply(env(Command::DeleteLayer {
        id: "L2".to_string(),
    }))
    .unwrap();
    e.apply(env(Command::Undo)).unwrap();
    e.apply(env(Command::Redo)).unwrap();
    let shadow = e.ptz_content().unwrap();
    assert_eq!(shadow.layers.len(), 2);
    assert!(shadow.layers.iter().all(|l| l.id != "L2"));
    assert!(e.replica_mut().unwrap().removed.contains_key("L2"));
}

#[test]
fn raster_add_layer_reconciles_into_shadow() {
    let mut e = seeded_engine();
    e.apply(env(Command::AddLayer {
        id: "Minted-id".to_string(),
        name: "Minted".to_string(),
        width: 100.0,
        height: 100.0,
        index: 0,
        x: Some(7.0),
        y: Some(9.0),
        layer_type: None,
        shape_params: None,
        text_data: None,
    }))
    .unwrap();
    let shadow = e.ptz_content().unwrap();
    assert_eq!(shadow.layers.len(), 4, "engine-minted raster is inserted");
    let added = shadow
        .layers
        .iter()
        .find(|layer| layer.id == "Minted-id")
        .expect("the added raster is present");
    assert_eq!(added.layer_type, LayerType::Raster);
    assert_eq!((added.transform.x, added.transform.y), (7.0, 9.0));
    assert!(!e.replica_incomplete(), "a raster is fully reconstructible");
}

#[test]
fn typed_shape_and_text_add_layers_reconcile_into_shadow() {
    let mut e = seeded_engine();
    let shape_params = canon_layer(2).shape_params.clone().expect("shape fixture");
    let text_data = canon_layer(3).text_data.clone().expect("text fixture");

    e.apply(env(Command::AddLayer {
        id: "typed-shape".to_string(),
        name: "Shape".to_string(),
        width: 40.0,
        height: 30.0,
        index: 0,
        x: None,
        y: None,
        layer_type: Some(LayerType::Shape),
        shape_params: Some(shape_params.clone()),
        text_data: None,
    }))
    .unwrap();

    let shape = e
        .ptz_content()
        .unwrap()
        .layers
        .iter()
        .find(|layer| layer.id == "typed-shape")
        .expect("typed shape is retained");
    assert_eq!(shape.layer_type, LayerType::Shape);
    assert_eq!((shape.width, shape.height), (40.0, 30.0));
    assert_eq!(shape.shape_params, Some(shape_params));
    assert!(shape.text_data.is_none());

    e.apply(env(Command::AddLayer {
        id: "typed-text".to_string(),
        name: "Text".to_string(),
        width: 60.0,
        height: 20.0,
        index: 0,
        x: None,
        y: None,
        layer_type: Some(LayerType::Text),
        shape_params: None,
        text_data: Some(text_data.clone()),
    }))
    .unwrap();

    let shadow = e.ptz_content().unwrap();
    let text = shadow
        .layers
        .iter()
        .find(|layer| layer.id == "typed-text")
        .expect("typed text is retained");
    assert_eq!(shadow.layers.len(), 5);
    assert_eq!(text.layer_type, LayerType::Text);
    assert_eq!((text.width, text.height), (60.0, 20.0));
    assert_eq!(text.text_data, Some(text_data));
    assert!(text.shape_params.is_none());
    assert!(
        !e.replica_incomplete(),
        "complete typed metadata is not incomplete"
    );
}

#[test]
fn full_reseed_clears_incomplete_and_tombstones() {
    let mut e = seeded_engine();
    e.apply(env(Command::DeleteLayer {
        id: "L2".to_string(),
    }))
    .unwrap();
    e.apply(env(Command::AddLayer {
        id: "Minted-id".to_string(),
        name: "Minted".to_string(),
        width: 100.0,
        height: 100.0,
        index: 0,
        x: None,
        y: None,
        layer_type: Some(LayerType::Group),
        shape_params: None,
        text_data: None,
    }))
    .unwrap();
    assert!(e.replica_incomplete());

    // Rebuild a full document from the engine's CURRENT render layers (which now
    // include the minted one). A full push supplies real canonical data for it.
    let layers: Vec<PtzLayer> = e
        .snapshot()
        .layers
        .iter()
        .map(|r| {
            if let Some(seed) = (1..=3).find(|&i| canon_layer(i).id == r.id) {
                canon_layer(seed)
            } else {
                PtzLayer {
                    id: r.id.clone(),
                    name: r.name.clone(),
                    layer_type: LayerType::Raster,
                    visible: r.visible,
                    opacity: r.opacity,
                    locked: false,
                    is_background: None,
                    lock_transparency: None,
                    lock_position: None,
                    lock_rotation: None,
                    has_adjustments: None,
                    basic_adjustment: None,
                    resource_id: Some(r.resource_id),
                    blend_mode: BlendMode::Normal,
                    transform: Transform2D {
                        x: r.x,
                        y: r.y,
                        scale_x: r.scale_x,
                        scale_y: r.scale_y,
                        rotation: r.rotation,
                        flip_h: false,
                        flip_v: false,
                    },
                    width: 10.0,
                    height: 10.0,
                    shape_params: None,
                    text_data: None,
                }
            }
        })
        .collect();
    let full = PtzDocumentContent {
        id: "doc-1".to_string(),
        name: "D".to_string(),
        width: 800.0,
        height: 600.0,
        layers,
        selection: None,
    };
    e.seed_ptz(full.clone());
    assert!(!e.replica_incomplete(), "incomplete cleared by full push");
    assert!(
        e.replica_mut().unwrap().removed.is_empty(),
        "tombstones cleared"
    );
    assert_eq!(
        e.ptz_content().unwrap().layers.len(),
        3,
        "full doc incl minted layer"
    );
}

#[test]
fn noop_and_external_transition_leave_shadow_unchanged() {
    let mut e = seeded_engine();
    let before = e.ptz_content().unwrap().clone();
    e.apply(env(Command::Noop)).unwrap();
    assert_eq!(*e.ptz_content().unwrap(), before, "Noop unchanged");
    e.register_adapter("a");
    e.apply(env(Command::RecordExternalTransition {
        label: "x".to_string(),
        affected_layer_ids: vec![],
        adapter_id: "a".to_string(),
        token: "t".to_string(),
        memory_cost_bytes: 0,
        // Size-neutral transition: this test is about canonical-shadow refresh.
        doc_size_before: None,
        doc_size_after: None,
        minted_layer_ids: vec![],
    }))
    .unwrap();
    assert_eq!(
        *e.ptz_content().unwrap(),
        before,
        "RecordExternalTransition unchanged"
    );
    assert!(!e.replica_incomplete());
}

#[test]
fn rejected_command_does_not_touch_shadow() {
    let mut e = seeded_engine();
    let before = e.ptz_content().unwrap().clone();
    let res = e.apply(env_ev(
        Command::SetOpacity {
            id: "L1".to_string(),
            opacity: 0.9,
        },
        999,
    ));
    assert!(res.is_err(), "version mismatch rejected");
    assert_eq!(
        *e.ptz_content().unwrap(),
        before,
        "shadow untouched on rejection"
    );
}

#[test]
fn no_shadow_no_reconcile_overhead() {
    let mut e = DocumentCore::new();
    e.seed_layers(vec![render_layer(1), render_layer(2)], 0);
    assert!(e.ptz_content().is_none());
    e.apply(env(Command::SetOpacity {
        id: "L1".to_string(),
        opacity: 0.5,
    }))
    .unwrap();
    e.apply(env(Command::DeleteLayer {
        id: "L2".to_string(),
    }))
    .unwrap();
    e.apply(env(Command::Undo)).unwrap();
    e.apply(env(Command::Redo)).unwrap();
    assert!(e.ptz_content().is_none(), "still none; zero-cost reconcile");
}

#[test]
fn seed_ptz_pushes_order_to_engine() {
    // The canonical re-push channel is the authority for layer
    // order. seed_ptz up-projects the pushed vector in PUSH ORDER, so the
    // native engine order follows the canonical order, and the shadow mirrors it.
    let mut e = seeded_engine(); // engine [L1, L2, L3]
    // The canonical document reorders to [L2, L1, L3] and re-pushes.
    let mut doc = doc_3();
    doc.layers = vec![canon_layer(2), canon_layer(1), canon_layer(3)];
    e.seed_ptz(doc);
    e.apply(env(Command::Noop)).unwrap();
    let engine_ids: Vec<String> = e.snapshot().layers.iter().map(|l| l.id.clone()).collect();
    assert_eq!(
        engine_ids,
        vec!["L2".to_string(), "L1".to_string(), "L3".to_string()],
        "seed_ptz drives engine order from canonical push order"
    );
    let shadow_ids: Vec<&str> = e
        .ptz_content()
        .unwrap()
        .layers
        .iter()
        .map(|l| l.id.as_str())
        .collect();
    assert_eq!(
        shadow_ids,
        vec!["L2", "L1", "L3"],
        "shadow mirrors the pushed order"
    );
}

#[test]
fn reconcile_direct_permuted_iterator_follows_order() {
    let mut e = seeded_engine();
    // Permute the engine's current render layers and drive reconcile directly.
    let mut rl: Vec<LayerMeta> = e.snapshot().layers;
    rl.rotate_left(1); // [L2, L3, L1]
    e.replica_mut().unwrap().reconcile(rl.iter());
    let shadow = e.ptz_content().unwrap();
    let ids: Vec<&str> = shadow.layers.iter().map(|l| l.id.as_str()).collect();
    assert_eq!(ids, vec!["L2", "L3", "L1"], "follows the permuted iterator");
    assert_eq!(
        shadow.layers[0],
        canon_layer(2),
        "canonical-only fields preserved"
    );
}
