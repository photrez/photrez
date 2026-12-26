// Behavioral tests kept from the retired projection/replica bridge: what still
// matters is that the single owner stores pushed content verbatim, keeps its
// order and resource tokens, and that delete/undo/redo and partial-lock clears
// behave on the one layer model.

use super::base_layer;
use super::commands::env;
use crate::document::content::{
    BasicAdjustment, LayerType, PtzDocumentContent, PtzLayer, SelectionState,
};
use crate::engine::DocumentCore;
use crate::wire::command::*;

fn content(layers: Vec<PtzLayer>, width: f64, height: f64) -> PtzDocumentContent {
    PtzDocumentContent {
        id: "doc".into(),
        name: "Doc".into(),
        width,
        height,
        layers,
        selection: None,
    }
}

fn simple_layer(id: &str) -> PtzLayer {
    PtzLayer {
        id: id.into(),
        name: id.into(),
        ..base_layer()
    }
}

#[test]
fn seed_ptz_keeps_order_and_existing_resource_ids_and_mints_only_missing() {
    let mut first = simple_layer("L1");
    first.resource_id = Some(7);
    let mut second = simple_layer("L2");
    second.resource_id = None;
    let mut e = DocumentCore::new();
    e.seed_ptz(content(vec![first, second], 10.0, 10.0));
    let ids: Vec<&str> = e.layers().iter().map(|l| l.id.as_str()).collect();
    assert_eq!(ids, ["L1", "L2"], "pushed order is the engine order");
    assert_eq!(e.layers()[0].resource_id, Some(7), "existing token kept");
    let minted = e.layers()[1].resource_id.expect("missing token minted");
    // A later add must not collide with a seeded token.
    e.apply(env(Command::AddLayer {
        id: "L3".into(),
        name: "L3".into(),
        width: 1.0,
        height: 1.0,
        index: 0,
        x: None,
        y: None,
        layer_type: None,
        shape_params: None,
        text_data: None,
    }))
    .unwrap();
    assert_ne!(e.layers()[0].resource_id, Some(minted));
}

#[test]
fn seeded_selection_inverts_instead_of_selecting_all() {
    let mut doc = content(vec![simple_layer("L1")], 64.0, 64.0);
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
    e.seed_ptz(doc);
    e.apply(env(Command::InvertSelection)).unwrap();
    let selection = e.selection().expect("selection present");
    assert_eq!(selection.inverted, Some(true));
    assert_eq!(
        (selection.x, selection.y, selection.width, selection.height),
        (5.0, 6.0, 10.0, 10.0),
        "the saved rectangle inverts in place"
    );
}

#[test]
fn delete_then_undo_restores_the_layer_at_its_position_then_redo_removes_it() {
    let mut e = DocumentCore::new();
    e.seed_ptz(content(
        vec![simple_layer("L1"), simple_layer("L2"), simple_layer("L3")],
        10.0,
        10.0,
    ));
    e.apply(env(Command::DeleteLayer { id: "L2".into() }))
        .unwrap();
    assert_eq!(ids(&e), ["L1", "L3"]);
    e.apply(env(Command::Undo)).unwrap();
    assert_eq!(ids(&e), ["L1", "L2", "L3"], "undo restores the position");
    e.apply(env(Command::Redo)).unwrap();
    assert_eq!(ids(&e), ["L1", "L3"]);
}

fn ids(e: &DocumentCore) -> Vec<&str> {
    e.layers().iter().map(|l| l.id.as_str()).collect()
}

#[test]
fn undoing_a_partial_lock_restores_the_absent_form() {
    let mut e = DocumentCore::new();
    e.seed_ptz(content(vec![simple_layer("L1")], 10.0, 10.0));
    assert_eq!(e.layers()[0].lock_transparency, None);
    e.apply(env(Command::SetLocked {
        id: "L1".into(),
        kind: LockKind::Transparency,
        locked: true,
    }))
    .unwrap();
    assert_eq!(e.layers()[0].lock_transparency, Some(true));
    e.apply(env(Command::Undo)).unwrap();
    assert_eq!(
        e.layers()[0].lock_transparency,
        None,
        "an unlock must not invent a false the file never had"
    );
}

#[test]
fn clearing_adjustments_preserves_an_absent_flag_but_clears_a_present_one() {
    let mut never = simple_layer("L1");
    never.basic_adjustment = None;
    never.has_adjustments = None;
    let mut adjusted = simple_layer("L2");
    adjusted.basic_adjustment = Some(BasicAdjustment {
        brightness: 1.0,
        contrast: 0.0,
        saturation: 0.0,
    });
    adjusted.has_adjustments = None;
    let mut e = DocumentCore::new();
    e.seed_ptz(content(vec![never, adjusted], 10.0, 10.0));

    e.apply(env(Command::SetAdjustment {
        id: "L1".into(),
        adjustment: None,
    }))
    .unwrap();
    assert_eq!(e.layers()[0].has_adjustments, None);
    assert_eq!(e.layers()[0].basic_adjustment, None);

    e.apply(env(Command::SetAdjustment {
        id: "L2".into(),
        adjustment: None,
    }))
    .unwrap();
    assert_eq!(e.layers()[1].has_adjustments, Some(false));
    assert_eq!(e.layers()[1].basic_adjustment, None);
}

#[test]
fn redundant_unlock_keeps_an_absent_partial_lock() {
    let mut e = DocumentCore::new();
    e.seed_ptz(content(vec![simple_layer("L1")], 10.0, 10.0));
    e.apply(env(Command::SetLocked {
        id: "L1".into(),
        kind: LockKind::Transparency,
        locked: false,
    }))
    .unwrap();
    assert_eq!(e.layers()[0].lock_transparency, None);
    e.apply(env(Command::SetLocked {
        id: "L1".into(),
        kind: LockKind::Transparency,
        locked: true,
    }))
    .unwrap();
    e.apply(env(Command::SetLocked {
        id: "L1".into(),
        kind: LockKind::Transparency,
        locked: false,
    }))
    .unwrap();
    assert_eq!(e.layers()[0].lock_transparency, Some(false));
}

#[test]
fn seed_mints_tokens_that_do_not_collide_with_supplied_ones() {
    let mut supplied = simple_layer("L1");
    supplied.resource_id = Some(1);
    let mut missing = simple_layer("L2");
    missing.resource_id = None;
    let mut e = DocumentCore::new();
    e.seed_ptz(content(vec![missing, supplied], 10.0, 10.0));
    let tokens: Vec<_> = e.layers().iter().map(|l| l.resource_id).collect();
    assert!(
        tokens.iter().all(Option::is_some),
        "every layer has a token"
    );
    assert_ne!(tokens[0], tokens[1], "minted token avoids the supplied one");
}

#[test]
fn seed_mints_a_free_token_when_the_supplied_range_is_exhausted() {
    use crate::document::identity::ResourceId;

    let mut supplied = simple_layer("L1");
    supplied.resource_id = Some(ResourceId::MAX);
    let mut missing = simple_layer("L2");
    missing.resource_id = None;
    let mut e = DocumentCore::new();
    e.seed_ptz(content(vec![missing, supplied], 10.0, 10.0));
    let tokens: Vec<_> = e.layers().iter().map(|l| l.resource_id).collect();
    assert!(
        tokens.iter().all(Option::is_some),
        "every layer has a token"
    );
    assert_ne!(tokens[0], tokens[1], "minting skips the occupied maximum");
}

#[test]
fn crop_fill_bakes_and_clears_background_adjustment_values() {
    let mut background = simple_layer("bg");
    background.is_background = Some(true);
    background.basic_adjustment = Some(BasicAdjustment {
        brightness: 1.0,
        contrast: 0.0,
        saturation: 0.0,
    });
    background.has_adjustments = None;
    let mut e = DocumentCore::new();
    e.seed_ptz(content(vec![background], 10.0, 10.0));
    e.apply(env(Command::ApplyCrop {
        x: 0.0,
        y: 0.0,
        width: 10.0,
        height: 10.0,
        rotation: None,
        target_width: None,
        target_height: None,
        delete_cropped_pixels: false,
        fill_background: Some([255, 0, 0, 255]),
    }))
    .expect("fill_background bakes adjusted Background");
    let baked = e.layers.get(0).expect("bg");
    assert!(baked.basic_adjustment.is_none());
    assert_eq!(baked.opacity, 1.0);
}

#[test]
fn typed_add_without_its_payload_is_rejected_before_history() {
    let mut e = DocumentCore::new();
    let error = e
        .apply(env(Command::AddLayer {
            id: "shape".into(),
            name: "Shape".into(),
            width: 1.0,
            height: 1.0,
            index: 0,
            x: None,
            y: None,
            layer_type: Some(LayerType::Shape),
            shape_params: None,
            text_data: None,
        }))
        .unwrap_err();
    assert_eq!(error.code, "E_INVALID");
    assert_eq!(e.cursor(), 0);
    assert!(e.layers().is_empty());
}

#[test]
fn repush_does_not_mutate_doc_size_or_wipe_history() {
    let mut e = DocumentCore::new();
    e.seed_ptz(content(vec![simple_layer("L1")], 10.0, 10.0));
    assert_eq!(e.doc_size(), Some((10.0, 10.0)));
    e.apply(env(Command::ResizeCanvas {
        width: 20.0,
        height: 20.0,
    }))
    .unwrap();
    assert_eq!(e.doc_size(), Some((20.0, 20.0)));
    // A canonical re-push carries the file's old size; it must not override the
    // engine's live size or its history.
    e.seed_ptz(content(vec![simple_layer("L1")], 10.0, 10.0));
    assert_eq!(e.doc_size(), Some((20.0, 20.0)));
    assert!(e.can_undo(), "re-push keeps history");
}
