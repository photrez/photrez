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

/// Pins the 24px right inset the layout positions from.
#[test]
fn right_inset_pins_every_shot() {
    // The right edge is 1342.0 = 1366 - 24 in every recorded frame. The code
    // positions from the right edge via RIGHT_INSET + flex, so this verifies
    // the constant the layout depends on.
    assert!((RIGHT_INSET - 24.0).abs() < 0.001);
}
