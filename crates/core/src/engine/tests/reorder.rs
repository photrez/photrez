// Reorder undo/redo pins: the walker restores layer order exactly.
use super::commands::env;
use super::*;

fn layer_ids(e: &DocumentCore) -> Vec<String> {
    e.view().layers.iter().map(|l| l.id.clone()).collect()
}

// ---- extracted from document/tests/commands.rs ----

#[test]
fn reorder_undo_restores_layer_order() {
    let mut e = DocumentCore::new();
    e.seed_test_layers(vec![layer_with("L1", "A", 1), layer_with("L2", "B", 2)], 0);
    // move L1 (index 0) to index 1 -> [L2, L1]
    e.apply(env(Command::Reorder {
        id: "L1".into(),
        to: 1,
    }))
    .unwrap();
    let snap = e.view();
    let after: Vec<&str> = snap.layers.iter().map(|l| l.id.as_str()).collect();
    assert_eq!(after, vec!["L2", "L1"], "forward reorder");
    // undo -> must restore [L1, L2]
    e.apply(env(Command::Undo)).unwrap();
    let snap2 = e.view();
    let undone: Vec<&str> = snap2.layers.iter().map(|l| l.id.as_str()).collect();
    assert_eq!(undone, vec!["L1", "L2"], "undo must restore order");
}

#[test]
fn reorder_undo_after_addlayer_restores_order() {
    let mut e = DocumentCore::new();
    e.apply(env(Command::AddLayer {
        id: "L1".into(),
        name: "A".into(),
        width: 100.0,
        height: 100.0,
        index: 0,
        x: None,
        y: None,
        layer_type: None,
        shape_params: None,
        text_data: None,
    }))
    .unwrap();
    e.apply(env(Command::AddLayer {
        id: "L2".into(),
        name: "B".into(),
        width: 100.0,
        height: 100.0,
        index: 0,
        x: None,
        y: None,
        layer_type: None,
        shape_params: None,
        text_data: None,
    }))
    .unwrap();
    let before = layer_ids(&e);
    // move the top layer (index 0) to the bottom -> other layer on top
    let top = before[0].clone();
    let bottom = before.len() - 1;
    e.apply(env(Command::Reorder {
        id: top.clone(),
        to: bottom,
    }))
    .unwrap();
    let after = layer_ids(&e);
    assert_ne!(after, before, "reorder must change order");
    // undo -> must restore the exact pre-reorder order
    e.apply(env(Command::Undo)).unwrap();
    assert_eq!(
        layer_ids(&e),
        before,
        "undo after addlayer must restore order"
    );
}

// ── shape pins: the undo/redo delta must carry the ordered restatement ──

fn two_layer_engine() -> DocumentCore {
    let mut e = DocumentCore::new();
    e.seed_test_layers(vec![layer_with("L1", "A", 1), layer_with("L2", "B", 2)], 0);
    e
}

// Undo of a pure reorder restores the pre-reorder order exactly.
#[test]
fn reorder_undo_restores_pre_reorder_order() {
    let mut e = two_layer_engine();
    // forward: move L1 (index 0) -> index 1 => [L2, L1]
    e.apply(env(Command::Reorder {
        id: "L1".into(),
        to: 1,
    }))
    .unwrap();
    assert_eq!(layer_ids(&e), vec!["L2", "L1"], "forward reorder");
    // undo: restore pre-reorder order [L1, L2]
    e.apply(env(Command::Undo)).unwrap();
    assert_eq!(layer_ids(&e), vec!["L1", "L2"], "undo restores pre-order");
    assert_eq!(e.cursor(), 0, "undo keeps the entry, moves the cursor");
}

// Redo of a pure reorder re-applies the post-reorder order.
#[test]
fn reorder_redo_restores_post_reorder_order() {
    let mut e = two_layer_engine();
    e.apply(env(Command::Reorder {
        id: "L1".into(),
        to: 1,
    }))
    .unwrap(); // [L2, L1]
    e.apply(env(Command::Undo)).unwrap(); // [L1, L2]
    e.apply(env(Command::Redo)).unwrap(); // [L2, L1]
    assert_eq!(layer_ids(&e), vec!["L2", "L1"], "redo restores post-order");
    assert_eq!(e.cursor(), 1);
}

// A value change (SetOpacity) undo restores the pre-op value and keeps order.
#[test]
fn set_opacity_undo_restores_value_and_order() {
    let mut e = two_layer_engine();
    e.apply(env(Command::SetOpacity {
        id: "L1".into(),
        opacity: 0.3,
    }))
    .unwrap();
    assert_eq!(e.view().layers[0].opacity, 0.3);
    e.apply(env(Command::Undo)).unwrap();
    assert_eq!(layer_ids(&e), vec!["L1", "L2"], "undo keeps snapshot order");
    assert_eq!(
        e.view().layers[0].opacity,
        1.0,
        "undo restores pre-set opacity"
    );
}

// Undo with nothing on the stack (cursor at 0) is a no-op on the layer state.
#[test]
fn undo_at_cursor_zero_is_noop() {
    let mut e = two_layer_engine();
    let before = layer_ids(&e);
    e.apply(env(Command::Undo)).unwrap();
    assert_eq!(e.cursor(), 0);
    assert_eq!(
        layer_ids(&e),
        before,
        "undo with nothing to undo is a no-op"
    );
}
