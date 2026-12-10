use super::*;

/// `AppState::default()` has `dock_open`, `has_document` and
/// `chrome_visible` all `true` - the fields a derived `Default` would set
/// to `false`.
#[test]
fn default_state_has_document_and_dock_open() {
    let s = AppState::default();
    assert!(
        s.dock_open,
        "Default::dock_open must be true (not the derived false)"
    );
    assert!(
        s.has_document,
        "Default::has_document must be true (not the derived false)"
    );
    assert!(
        s.chrome_visible,
        "Default::chrome_visible must be true (not the derived false)"
    );
    assert_eq!(s.active_tool, ToolId::Move);
    assert_eq!(s.inspector_tab, InspectorTab::Properties);
    assert_eq!(s.layer_tab, LayerTab::Layers);
}

/// Brush defaults: 20 px, 80 % hard, full strength.
#[test]
fn brush_defaults_match_the_pinned_values() {
    let state = AppState::default();
    assert_eq!(state.brush_size, 20.0);
    assert_eq!(state.brush_hardness, 0.8);
    assert_eq!(state.brush_opacity, 1.0);
    assert_eq!(state.brush_flow, 1.0);
}

/// Moving a row onto a later row lands it at that row's old index.
///
/// RED proof: insert at `to_idx - 1` (a common off-by-one) and `[0, 1, 2]`
/// becomes `[1, 0, 2]`, so this fails.
#[test]
fn move_layer_reorders() {
    let mut state = AppState {
        layers: vec![
            LayerRow {
                id: 0,
                name: "0".into(),
                core_id: None,
            },
            LayerRow {
                id: 1,
                name: "1".into(),
                core_id: None,
            },
            LayerRow {
                id: 2,
                name: "2".into(),
                core_id: None,
            },
        ],
        ..AppState::default()
    };

    assert!(state.move_layer(0, 2), "moving 0 onto 2 must succeed");
    let ids: Vec<u64> = state.layers.iter().map(|l| l.id).collect();
    assert_eq!(ids, vec![1, 2, 0]);

    // The reverse direction inserts before the target.
    assert!(state.move_layer(0, 1), "moving 0 onto 1 must succeed");
    let ids: Vec<u64> = state.layers.iter().map(|l| l.id).collect();
    assert_eq!(ids, vec![0, 1, 2]);

    // A self-move is a success and changes nothing.
    assert!(state.move_layer(1, 1));
    let ids: Vec<u64> = state.layers.iter().map(|l| l.id).collect();
    assert_eq!(ids, vec![0, 1, 2]);
}

/// Unknown ids are a no-op, not a panic and not a partial reorder.
///
/// RED proof: dropping either `position` lookup (e.g. `unwrap_or(0)`) makes
/// one of these assertions fail.
#[test]
fn move_layer_unknown_id_is_noop() {
    let mut state = AppState {
        layers: vec![
            LayerRow {
                id: 0,
                name: "0".into(),
                core_id: None,
            },
            LayerRow {
                id: 1,
                name: "1".into(),
                core_id: None,
            },
        ],
        ..AppState::default()
    };
    let before = state.layers.clone();

    assert!(!state.move_layer(9, 1), "unknown source must fail");
    assert_eq!(state.layers, before);
    assert!(!state.move_layer(0, 9), "unknown target must fail");
    assert_eq!(state.layers, before);
    assert!(!state.move_layer(9, 9), "both unknown must fail");
    assert_eq!(state.layers, before);
}
