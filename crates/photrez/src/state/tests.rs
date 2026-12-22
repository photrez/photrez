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

/// The stroke controls act on the selected shape's outline, not the next-shape default.
#[test]
fn effective_shape_stroke_prefers_the_selected_shape() {
    use photrez_core::document::layer_params::{ShapeParams, ShapeStroke};

    let s = AppState::default();
    assert!(!s.effective_shape_stroke(), "no layer reads the default");
    let s = AppState {
        selected_shape: Some(ShapeParams {
            stroke: ShapeStroke {
                enabled: true,
                ..Default::default()
            },
            ..Default::default()
        }),
        ..s
    };
    assert!(
        s.effective_shape_stroke(),
        "the selected shape's enabled outline wins over the default"
    );
}

/// Every floating surface that can cover the canvas releases its hover.
#[test]
fn overlay_owns_canvas_covers_every_floating_surface() {
    let mut s = AppState::default();
    assert!(!s.overlay_owns_canvas());
    s.more_open = true;
    assert!(
        s.overlay_owns_canvas(),
        "the overflow panel owns the canvas"
    );
    s.more_open = false;
    s.layer_context_menu = Some((0.0, 0.0, "layer".to_string()));
    assert!(s.overlay_owns_canvas(), "the layer menu owns the canvas");
    s.layer_context_menu = None;
    s.stroke_popover_open = true;
    assert!(s.overlay_owns_canvas(), "the shape stroke popover owns it");
    s.stroke_popover_open = false;
    s.text_stroke_popover_open = true;
    assert!(s.overlay_owns_canvas(), "the text stroke popover owns it");
    s.text_stroke_popover_open = false;
    s.crop.unit_open = true;
    assert!(s.overlay_owns_canvas(), "the crop unit list owns it");
    s.crop.unit_open = false;
    s.brush_menu = Some((10.0, 20.0));
    assert!(s.overlay_owns_canvas(), "the brush menu owns it");
}

/// A Background refuses size rows; an ordinary position lock refuses only X/Y.
#[test]
fn transform_readout_editability_splits_background_from_position_lock() {
    let readout = LayerTransformReadout {
        x: 0.0,
        y: 0.0,
        width: 10.0,
        height: 10.0,
        rotation: 0.0,
        scale_x: 1.0,
        scale_y: 1.0,
        locked: false,
        lock_position: true,
        lock_rotation: false,
        background: true,
        flipped: false,
    };
    assert!(!readout.editable('x'), "a locked Background refuses X");
    assert!(!readout.editable('w'), "a locked Background refuses width");
    let background_unlocked = LayerTransformReadout {
        lock_position: false,
        ..readout
    };
    assert!(
        background_unlocked.editable('w'),
        "an explicitly unlocked Background keeps width"
    );
    let position_locked = LayerTransformReadout {
        background: false,
        ..readout
    };
    assert!(!position_locked.editable('x'), "a position lock stops X");
    assert!(position_locked.editable('w'), "a position lock keeps width");
}

/// Brush defaults: 20 px, 80 % hard, full strength.
#[test]
fn brush_defaults_match_the_pinned_values() {
    let state = AppState::default();
    assert_eq!(state.brush.size, 20.0);
    assert_eq!(state.brush.hardness, 0.8);
    assert_eq!(state.brush.opacity, 1.0);
    assert_eq!(state.brush.flow, 1.0);
}

/// Moving a row onto a later row lands it at that row's old index.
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

/// A modal owns the slider targets: only the one its dialog renders answers.
#[test]
fn a_modal_only_allows_its_own_slider() {
    use crate::state::{DialogId, SliderTarget};
    let mut s = AppState::default();
    assert!(s.slider_target_allowed(SliderTarget::LayerOpacity));
    s.active_dialog = Some(DialogId::Export);
    assert!(s.slider_target_allowed(SliderTarget::ExportQuality));
    assert!(!s.slider_target_allowed(SliderTarget::LayerOpacity));
    s.active_dialog = Some(DialogId::Print);
    assert!(s.slider_target_allowed(SliderTarget::PrintScale));
    assert!(!s.slider_target_allowed(SliderTarget::ExportQuality));
    s.active_dialog = Some(DialogId::About);
    assert!(!s.slider_target_allowed(SliderTarget::PrintScale));
}
