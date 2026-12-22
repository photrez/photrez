use super::*;

/// Pins the two geometry constants the stack layout depends on.
#[test]
fn stack_height_is_three_toasts_two_gaps() {
    let stacked = 3.0 * TOAST_H + 2.0 * TOAST_GAP;
    assert!(
        (stacked - 126.25).abs() < 0.001,
        "stacked height {} != 126.25",
        stacked
    );
    // And the single height matches the manifest's 36.75.
    assert!((TOAST_H - 36.75).abs() < 0.001);
}

/// Side-by-side dock: clear its width plus the 16px canvas gap.
#[test]
fn insets_clear_the_side_by_side_dock() {
    assert_eq!(canvas_insets(true, true, 533.0, 24.0), (549.0, 40.0));
}

/// Stacked dock: the narrower column is what the toast clears.
#[test]
fn insets_clear_the_stacked_dock() {
    assert_eq!(canvas_insets(true, true, 280.0, 24.0), (296.0, 40.0));
}

/// Hidden dock: only the canvas gap remains on the right.
#[test]
fn hidden_dock_keeps_only_the_canvas_gap() {
    assert_eq!(canvas_insets(false, true, 533.0, 24.0), (16.0, 40.0));
}

/// Hidden chrome: the toasts sit 16px from the full-canvas edges.
#[test]
fn hidden_chrome_leaves_the_full_canvas() {
    assert_eq!(canvas_insets(true, false, 533.0, 24.0), (16.0, 16.0));
}

/// The entrance runs only when motion is allowed and the frame is live.
#[test]
fn entrance_animation_respects_motion_and_test_snap() {
    assert!(entrance_animates(false, false));
    assert!(!entrance_animates(true, false), "reduce_motion snaps");
    assert!(
        !entrance_animates(false, true),
        "tests see the settled frame"
    );
}
