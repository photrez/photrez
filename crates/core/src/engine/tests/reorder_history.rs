// Canonical-seed up-projection + walker survivor/order pins.
use super::commands::env;
use super::*;

// ── seed_ptz up-projection + walker Remove-guard ──────────
// Self-contained helpers (the canonical-seed helpers live in a sibling module and
// are private, so we re-derive minimal ones here).

fn mk_layer(id: &str, name: &str, rid: u32) -> LayerMeta {
    LayerMeta {
        id: id.to_string(),
        name: name.to_string(),
        visible: true,
        opacity: 1.0,
        resource_id: rid,
        x: 0.0,
        y: 0.0,
        scale_x: 1.0,
        scale_y: 1.0,
        rotation: 0.0,
        dirty_rect: None,
        ..Default::default()
    }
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

fn layer_ids(e: &DocumentCore) -> Vec<String> {
    e.snapshot().layers.iter().map(|l| l.id.clone()).collect()
}

fn rid_of(e: &DocumentCore, id: &str) -> u32 {
    e.snapshot()
        .layers
        .into_iter()
        .find(|l| l.id == id)
        .expect("layer present")
        .resource_id
}

/// Apply a layer-set delta to an id vector the way the host would, to observe
/// what the host's layer membership becomes after receiving the walker delta.
fn apply_delta_to_ids(ids: &[String], changes: &[LayerChange]) -> Vec<String> {
    let mut set: Vec<String> = ids.to_vec();
    for c in changes {
        match c {
            LayerChange::Upsert { layer } => {
                if let Some(pos) = set.iter().position(|i| i == &layer.id) {
                    set[pos] = layer.id.clone();
                } else {
                    set.push(layer.id.clone());
                }
            }
            LayerChange::Remove { id, .. } => {
                set.retain(|i| i != id);
            }
        }
    }
    set
}

/// Open-seed idempotence. Seeding layers and then a canonical re-push carrying
/// the SAME truth must be idempotent: no layer change, no resource-id change, no
/// document-version bump, and no history entry.
#[test]
fn open_seed_repush_is_idempotent() {
    let mut e = DocumentCore::new();
    e.seed_layers(
        vec![mk_layer("bg", "Background", 1), mk_layer("A", "A", 2)],
        0,
    );
    let before_ids = layer_ids(&e);
    let before_rids: Vec<u32> = e.snapshot().layers.iter().map(|l| l.resource_id).collect();
    let before_version = e.version;
    // Re-push the same truth through the canonical channel (the mirrored-commit path).
    e.seed_ptz(canon_doc("doc", 100.0, 100.0, &["bg", "A"]));
    assert_eq!(
        layer_ids(&e),
        before_ids,
        "ids unchanged by idempotent re-push"
    );
    assert_eq!(
        e.snapshot()
            .layers
            .iter()
            .map(|l| l.resource_id)
            .collect::<Vec<u32>>(),
        before_rids,
        "resource ids preserved by idempotent re-push"
    );
    assert_eq!(e.version, before_version, "seed_ptz never bumps the DV");
    assert_eq!(e.entries.len(), 0, "seed_ptz records no history entry");
}

/// a legacy commit re-push carrying a host-originated layer alongside a
/// known one must mint a fresh non-zero resource id for the unknown layer, preserve
/// the known layer's resource id, record no history entry, and not bump the DV.
#[test]
fn canonical_push_mints_unknown_and_preserves_known_rid() {
    let mut e = DocumentCore::new();
    e.seed_layers(vec![mk_layer("bg", "Background", 1)], 0);
    e.seed_ptz(canon_doc("doc", 100.0, 100.0, &["bg"])); // shadow baseline
    let before_version = e.version;
    // Legacy commit re-push carrying a host-originated layer `d1` next to `bg`.
    e.seed_ptz(canon_doc("doc", 100.0, 100.0, &["bg", "d1"]));
    assert_eq!(
        layer_ids(&e),
        vec!["bg".to_string(), "d1".to_string()],
        "d1 added in push order"
    );
    assert_eq!(rid_of(&e, "bg"), 1, "known layer resource id preserved");
    let d1_rid = rid_of(&e, "d1");
    assert_ne!(d1_rid, 0, "minted resource id is never 0");
    assert_eq!(d1_rid, 2, "minted from the next_resource frontier");
    assert_eq!(e.version, before_version, "no document-version bump");
    assert_eq!(e.entries.len(), 0, "no history entry for a re-push");
    assert_eq!(
        e.ptz_content()
            .unwrap()
            .layers
            .iter()
            .map(|l| l.id.clone())
            .collect::<Vec<String>>(),
        vec!["bg".to_string(), "d1".to_string()],
        "shadow mirrors the current engine truth"
    );
}

/// a re-push missing an engine id must drop that id from the native set
/// (a re-push missing an id is a host-originated delete). NOTE on pixel-store: the
/// engine LayerSet owns no pixel buffers - the host owns pixel lifecycle and orphans
/// buffers until document close (see `structural_arms_never_drop_pixel_store_buffers`),
/// so dropping from the LayerSet needs no additional engine-side cleanup; this is
/// consistent with how the DeleteLayer arm already behaves.
#[test]
fn canonical_push_drops_engine_id_absent_from_push() {
    let mut e = DocumentCore::new();
    e.seed_layers(vec![mk_layer("bg", "Background", 1)], 0);
    // Re-push that OMITS bg (a host-originated delete mirrored through the channel).
    e.seed_ptz(canon_doc("doc", 100.0, 100.0, &[]));
    assert!(
        layer_ids(&e).is_empty(),
        "engine id absent from the push is dropped"
    );
}

/// the walker guard soundness core. Route AddLayer X, then a canonical re-push
/// that ADDS a foreign layer `d1` (membership change), then undo X. X must be gone
/// but `d1` must SURVIVE: without the walker guard the undo delta would also carry
/// Remove{d1} and the host would lose the foreign layer (the data-loss class). The
/// native undo swaps the layer set to the entry's before (dropping d1 from the
/// engine internals); the guarded DELTA preserves d1, and the next sync re-projects
/// it - this is the disclosed (documented) limitation, healed at the next forward commit.
#[test]
fn undo_of_native_add_keeps_foreign_layer() {
    let mut e = DocumentCore::new();
    e.seed_layers(vec![mk_layer("bg", "Background", 1)], 0);
    // Route AddLayer X (native): before=[bg], after=[X, bg].
    e.apply(env(Command::AddLayer {
        id: "X".into(),
        name: "X".into(),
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
    // Canonical re-push that adds a foreign layer d1 (membership change).
    e.seed_ptz(canon_doc("doc", 100.0, 100.0, &["X", "bg", "d1"]));
    assert_eq!(
        layer_ids(&e),
        vec!["X".to_string(), "bg".to_string(), "d1".to_string()],
        "push added d1"
    );

    let pre_undo = layer_ids(&e);
    let res = e.apply(env(Command::Undo)).unwrap();
    let changes = res.delta.changes;
    // X is removed (it was introduced by the entry under undo).
    assert!(
        changes
            .iter()
            .any(|c| matches!(c, LayerChange::Remove { id, .. } if id == "X")),
        "undo removes the entry's own introduced layer X"
    );
    // d1 is NOT removed: the guard scopes removal to after \ before = {X} only.
    assert!(
        !changes
            .iter()
            .any(|c| matches!(c, LayerChange::Remove { id, .. } if id == "d1")),
        "undo must NOT remove the foreign layer d1 (data-loss class dead)"
    );
    // Prove the host keeps d1 when it applies the delta.
    let host_after = apply_delta_to_ids(&pre_undo, &changes);
    assert!(!host_after.contains(&"X".to_string()), "host lost X");
    assert!(
        host_after.contains(&"d1".to_string()),
        "host keeps the foreign layer d1"
    );

    // Redo X: restore after=[X, bg]; the redo whitelist is before \ after = {} so d1
    // (already dropped from the engine set by the swap) is never re-removed and the
    // host still keeps it.
    let res_redo = e.apply(env(Command::Redo)).unwrap();
    let changes_redo = res_redo.delta.changes;
    assert!(
        changes_redo
            .iter()
            .any(|c| matches!(c, LayerChange::Upsert { layer } if layer.id == "X")),
        "redo re-adds X"
    );
    assert!(
        !changes_redo
            .iter()
            .any(|c| matches!(c, LayerChange::Remove { id, .. } if id == "d1")),
        "redo must NOT remove the foreign layer d1"
    );
    let host_after_redo = apply_delta_to_ids(&host_after, &changes_redo);
    assert!(
        host_after_redo.contains(&"d1".to_string()),
        "d1 intact after redo"
    );
}

/// Cross-sync reorder-undo pin (honest shape, per audit): a pure reorder undone
/// AFTER a canonical push changed membership. Guarantees asserted DIRECTLY:
/// (1) MEMBERSHIP - d1 survives in the engine AND no Remove(d1) in the delta;
/// (2) ENGINE ORDER - the walker merged the captured entry vector with the
/// foreign survivor. Here the push placed d1 last, and the captured vector
/// [A, B] is restored ahead of it, so the survivor sits at its push position
/// (bounded: a survivor the entry's capture predates is placed by current
/// order, never dropped);
/// (3) DELTA SHAPE - the delta carries the FULL ordered restatement
/// (A, B, d1), so the host's order-aware consumer reconstructs the merged
/// order from the delta alone rather than tail-appending.
/// The counterpart for a host-handoff (external) entry - whose captured set
/// makes the order restorable natively - is covered by the `external_*` tests
/// below.
#[test]
fn reorder_undo_across_membership_change_restores_order_with_foreign_survivor() {
    let mut e = DocumentCore::new();
    e.seed_layers(vec![mk_layer("A", "A", 1), mk_layer("B", "B", 2)], 0);
    // Forward reorder: A <-> B (pure order change, no value change).
    e.apply(env(Command::Reorder {
        id: "A".into(),
        to: 1,
    }))
    .unwrap();
    // Host-sync re-push that ADDS a foreign layer `d1` (membership change).
    e.seed_ptz(canon_doc("doc", 100.0, 100.0, &["B", "A", "d1"]));
    // Undo the reorder.
    let res = e.apply(env(Command::Undo)).unwrap();
    let changes = res.delta.changes;
    // (1) Membership: no Remove(d1) in the delta, and d1 present in the engine.
    assert!(
        !changes
            .iter()
            .any(|c| matches!(c, LayerChange::Remove { id, .. } if id == "d1")),
        "external layer must survive the reorder undo (no Remove in delta)"
    );
    // (2) Engine order: captured [A, B] first, foreign survivor after it at its
    // push position - asserted directly against the engine, independent of the delta.
    assert_eq!(
        layer_ids(&e),
        vec!["A".to_string(), "B".to_string(), "d1".to_string()],
        "engine restores captured order and keeps the foreign survivor at its push position"
    );
    // (3) Delta shape: the merged restate carries the FULL ordered
    // restatement - every merged layer upserted in merged order [A, B, d1].
    // The foreign survivor d1 follows the captured [A, B], which equals its
    // push position here (the push placed it last).
    let upserts: Vec<&str> = changes
        .iter()
        .filter_map(|c| match c {
            LayerChange::Upsert { layer } => Some(layer.id.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(
        upserts,
        vec!["A", "B", "d1"],
        "merged restate upserts every layer in merged order (got {upserts:?})"
    );
}
