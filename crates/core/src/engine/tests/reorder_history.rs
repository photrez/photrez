// Canonical-seed push pins under the single-owner model: seed_ptz replaces the
// layer set verbatim, mints resource ids for layers without one, and never
// touches the version or the history stream.
use super::SeedTestLayers;
use super::commands::env;
use super::*;

fn layer_ids(e: &DocumentCore) -> Vec<String> {
    e.view().layers.iter().map(|l| l.id.clone()).collect()
}

fn canon_layer(id: &str) -> PtzLayer {
    PtzLayer {
        id: id.to_string(),
        name: id.to_string(),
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
        width: 10.0,
        height: 10.0,
        shape_params: None,
        text_data: None,
        mask: None,
        clipping_mask: None,
    }
}

fn canon_doc(id: &str, w: f64, h: f64, layers: &[&str]) -> PtzDocumentContent {
    PtzDocumentContent {
        id: id.to_string(),
        name: "n".to_string(),
        width: w,
        height: h,
        layers: layers.iter().map(|s| canon_layer(s)).collect(),
        selection: None,
    }
}

/// Open-seed idempotence: pushing the same ids keeps the layer ids, the
/// document version, and the (empty) history stream unchanged.
#[test]
fn open_seed_repush_keeps_ids_version_and_history() {
    let mut e = DocumentCore::new();
    e.seed_test_layers(
        vec![layer_with("bg", "Background", 1), layer_with("A", "A", 2)],
        0,
    );
    let before_ids = layer_ids(&e);
    let before_version = e.version;
    e.seed_ptz(canon_doc("doc", 100.0, 100.0, &["bg", "A"]));
    assert_eq!(layer_ids(&e), before_ids, "ids unchanged by re-push");
    assert_eq!(e.version, before_version, "seed_ptz never bumps the DV");
    assert_eq!(e.entries.len(), 0, "seed_ptz records no history entry");
}

/// A push carrying layers without a resource id mints one for each, in push
/// order, from the engine frontier; it records no history entry and does not
/// bump the document version.
#[test]
fn canonical_push_mints_resource_ids_without_history() {
    let mut e = DocumentCore::new();
    e.seed_test_layers(vec![layer_with("bg", "Background", 1)], 0);
    let before_version = e.version;
    e.seed_ptz(canon_doc("doc", 100.0, 100.0, &["bg", "d1"]));
    assert_eq!(layer_ids(&e), vec!["bg".to_string(), "d1".to_string()]);
    let rids: Vec<Option<ResourceId>> = e.view().layers.iter().map(|l| l.resource_id).collect();
    assert_eq!(
        rids,
        vec![Some(2), Some(3)],
        "minted in push order from the next_resource frontier"
    );
    assert_eq!(e.version, before_version, "no document-version bump");
    assert_eq!(e.entries.len(), 0, "no history entry for a re-push");
}

/// A re-push missing an engine id drops that id from the layer set (a re-push
/// missing an id is a host-originated delete). The engine owns no pixel
/// buffers, so the host keeps pixel lifecycle.
#[test]
fn canonical_push_drops_engine_id_absent_from_push() {
    let mut e = DocumentCore::new();
    e.seed_test_layers(vec![layer_with("bg", "Background", 1)], 0);
    e.seed_ptz(canon_doc("doc", 100.0, 100.0, &[]));
    assert!(
        layer_ids(&e).is_empty(),
        "engine id absent from the push is dropped"
    );
}

/// A push in a different order drives the engine order verbatim.
#[test]
fn canonical_push_drives_engine_order() {
    let mut e = DocumentCore::new();
    e.seed_test_layers(vec![layer_with("A", "A", 1), layer_with("B", "B", 2)], 0);
    e.seed_ptz(canon_doc("doc", 100.0, 100.0, &["B", "A"]));
    assert_eq!(layer_ids(&e), vec!["B".to_string(), "A".to_string()]);
}

#[test]
fn seed_ptz_keeps_doc_size_when_already_set() {
    let mut e = DocumentCore::new();
    e.seed_ptz(canon_doc("doc", 100.0, 100.0, &[]));
    e.seed_ptz(canon_doc("doc", 999.0, 888.0, &[]));
    assert_eq!(e.doc_size(), Some((100.0, 100.0)));
}

// Keep `env` used: an AddLayer followed by a push and Undo proves the push
// leaves the captured history entry intact.
#[test]
fn repush_after_addlayer_keeps_history_entry() {
    let mut e = DocumentCore::new();
    e.apply(env(Command::AddLayer {
        id: "A".into(),
        name: "A".into(),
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
    e.seed_ptz(canon_doc("doc", 100.0, 100.0, &["A"]));
    assert_eq!(e.entries.len(), 1, "re-push must not wipe history");
    assert_eq!(e.cursor, 1, "re-push must not reset the cursor");
    e.apply(env(Command::Undo)).unwrap();
    assert_eq!(layer_ids(&e), Vec::<String>::new(), "undo removes A");
}
