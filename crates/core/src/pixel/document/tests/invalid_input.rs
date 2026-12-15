use super::{reg, tile};
use crate::pixel::Document;

#[derive(Debug, PartialEq, Eq)]
struct ObservableLayerState {
    width: u32,
    height: u32,
    bytes: Vec<u8>,
    epoch: u64,
    cursor: usize,
    version: u64,
    history: Option<(usize, usize, usize, Vec<String>)>,
}

fn observable_layer_state(r: &Document, layer_id: &str) -> ObservableLayerState {
    let layer = r.get_layer(layer_id).expect("layer exists");
    let history = Some({
        let h = &r.history;
        let total = h.entries.len();
        let undo = h.cursor();
        let mut affected: Vec<String> = h
            .entries
            .iter()
            .flat_map(|e| e.affected_layer_ids.iter().cloned())
            .collect();
        affected.sort();
        affected.dedup();
        (total, undo, total - undo.min(total), affected)
    });
    ObservableLayerState {
        width: layer.width,
        height: layer.height,
        bytes: layer.to_row_major(),
        epoch: r.get_epoch(layer_id).expect("epoch exists"),
        cursor: r.history_cursor(),
        version: r.history_version(),
        history,
    }
}

fn seed_layer_with_history(r: &mut Document) {
    r.add_layer("layer", 2, 2, vec![0; 16]).expect("valid seed");
    r.apply_pixel_patch("layer", vec![tile(0, 0, 2, 2, 7)])
        .expect("valid history entry");
}

#[test]
fn invalid_layer_seed_returns_error_without_mutation() {
    let mut r = reg();
    seed_layer_with_history(&mut r);
    let before = observable_layer_state(&r, "layer");

    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        r.add_layer("layer", 2, 2, vec![9; 15])
    }));
    assert!(matches!(result, Ok(Err(ref error)) if error == "pixel buffer size mismatch"));
    assert_eq!(observable_layer_state(&r, "layer"), before);

    let missing_doc_result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        r.add_layer("layer", 1, 1, Vec::new())
    }));
    assert!(
        matches!(missing_doc_result, Ok(Err(ref error)) if error == "pixel buffer size mismatch")
    );
    assert_eq!(r.history_cursor(), before.cursor);
}

#[test]
fn invalid_layer_resize_returns_error_without_mutation() {
    let mut r = reg();
    seed_layer_with_history(&mut r);
    let before = observable_layer_state(&r, "layer");

    for (width, height, expected_error) in [
        (0, 4, "invalid pixel dimensions"),
        (u32::MAX, u32::MAX, "pixel buffer size overflow"),
        (3, 2, "pixel buffer size mismatch"),
    ] {
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            r.resize_layer("layer", width, height, Vec::new())
        }));
        assert!(
            matches!(result, Ok(Err(ref error)) if error == expected_error),
            "resize {width}x{height} should return {expected_error:?}"
        );
        assert_eq!(observable_layer_state(&r, "layer"), before);
    }
}

#[test]
fn zero_by_zero_empty_layer_remains_valid() {
    let mut r = reg();
    r.add_layer("layer", 0, 0, Vec::new())
        .expect("empty layer seed");

    let layer = r.get_layer("layer").expect("empty layer exists");
    assert_eq!((layer.width, layer.height), (0, 0));
    assert!(layer.to_row_major().is_empty());
    assert_eq!(r.get_epoch("layer").unwrap(), 0);
    assert_eq!(r.history_cursor(), 0);
    assert_eq!(r.history.entries.len(), 0);
}

#[test]
fn write_region_rejects_overflowing_geometry_without_mutation() {
    let mut r = reg();
    r.add_layer("layer", 4, 4, vec![0; 4 * 4 * 4])
        .expect("valid seed");
    r.write_region("layer", 0, 0, 1, 1, vec![7; 4])
        .expect("valid history entry");
    let before = observable_layer_state(&r, "layer");

    for (x, y, width, height, rgba) in [
        (i64::MAX, 0, 1, 1, vec![9; 4]),
        (0, i64::MAX, 1, 1, vec![9; 4]),
        (1, 1, usize::MAX, 1, Vec::new()),
    ] {
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            r.write_region("layer", x, y, width, height, rgba)
        }));
        assert!(
            matches!(result, Ok(None)),
            "overflowing region {x},{y} {width}x{height} must return None without panic"
        );
        assert_eq!(observable_layer_state(&r, "layer"), before);
    }
}

#[test]
fn write_region_rejects_length_mismatch_without_mutation_then_accepts_valid_write() {
    let mut r = reg();
    seed_layer_with_history(&mut r);
    let before = observable_layer_state(&r, "layer");

    let invalid = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        r.write_region("layer", 0, 0, 1, 1, vec![9; 3])
    }));
    assert!(matches!(invalid, Ok(None)));
    assert_eq!(observable_layer_state(&r, "layer"), before);

    let (_, epoch, version) = r
        .write_region("layer", 1, 1, 1, 1, vec![9; 4])
        .expect("valid write after refusal");
    let after = observable_layer_state(&r, "layer");
    assert_eq!(&after.bytes[12..16], &[9; 4]);
    assert_eq!(after.epoch, before.epoch + 1);
    assert_eq!(after.cursor, before.cursor + 1);
    assert_ne!(after.version, before.version);
    assert_eq!(after.version, version);
    assert_eq!(epoch, after.epoch);
    assert_ne!(after.history, before.history);
}

#[test]
fn write_region_rejects_rgba_length_overflow_without_mutation() {
    let mut r = reg();
    seed_layer_with_history(&mut r);
    let before = observable_layer_state(&r, "layer");
    let width = usize::MAX / 4 + 1;

    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        r.write_region("layer", 0, 0, width, 2, Vec::new())
    }));
    assert!(matches!(result, Ok(None)));
    assert_eq!(observable_layer_state(&r, "layer"), before);
}
