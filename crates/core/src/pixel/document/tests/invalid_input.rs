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
            .flat_map(|e| match &e.payload {
                crate::engine::history::EntryPayload::Pixel { layer_id, .. } => {
                    vec![layer_id.clone()]
                }
                crate::engine::history::EntryPayload::MultiPixel { deltas } => {
                    deltas.iter().map(|d| d.layer_id.clone()).collect()
                }
                crate::engine::history::EntryPayload::Native { .. }
                | crate::engine::history::EntryPayload::Mask { .. } => Vec::new(),
            })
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
            r.add_layer("layer", width, height, Vec::new())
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

#[test]
fn apply_command_rejects_mismatched_pixel_bakes_without_mutation() {
    use crate::document::content::{BasicAdjustment, LayerType, ShapeParams};
    use crate::wire::command::{Command, RasterizePixels};

    let mut doc = reg();
    doc.apply_command((
        Command::AddLayer {
            id: "r1".to_string(),
            name: "Raster".to_string(),
            width: 2.0,
            height: 2.0,
            index: 0,
            x: None,
            y: None,
            layer_type: Some(LayerType::Raster),
            shape_params: None,
            text_data: None,
        },
        None,
    ))
    .unwrap();
    doc.add_layer("r1", 2, 2, vec![10; 16]).unwrap();
    doc.apply_command((
        Command::SetAdjustment {
            id: "r1".to_string(),
            adjustment: Some(BasicAdjustment {
                brightness: 10.0,
                contrast: 0.0,
                saturation: 0.0,
            }),
        },
        None,
    ))
    .unwrap();

    let shape = ShapeParams {
        width: 4.0,
        height: 4.0,
        ..ShapeParams::default()
    };
    doc.apply_command((
        Command::AddLayer {
            id: "s1".to_string(),
            name: "Shape".to_string(),
            width: 4.0,
            height: 4.0,
            index: 1,
            x: None,
            y: None,
            layer_type: Some(LayerType::Shape),
            shape_params: Some(shape),
            text_data: None,
        },
        None,
    ))
    .unwrap();
    doc.apply_command((
        Command::SetAdjustment {
            id: "s1".to_string(),
            adjustment: Some(BasicAdjustment {
                brightness: 10.0,
                contrast: 0.0,
                saturation: 0.0,
            }),
        },
        None,
    ))
    .unwrap();

    let before_version = doc.history_version();
    let before_cursor = doc.history_cursor();
    let before_r1 = observable_layer_state(&doc, "r1");

    // Wrong dimensions for raster adjustment bake.
    let err = doc
        .apply_command((
            Command::ApplyBasicAdjustment {
                id: "r1".to_string(),
                pixels: Some(RasterizePixels {
                    width: 3.0,
                    height: 2.0,
                    rgba: vec![20; 24],
                }),
            },
            None,
        ))
        .expect_err("mismatched adjustment dimensions must reject");
    assert_eq!(err.code, "E_INVALID");

    // Non-raster layer adjustment bake.
    let err = doc
        .apply_command((
            Command::ApplyBasicAdjustment {
                id: "s1".to_string(),
                pixels: Some(RasterizePixels {
                    width: 4.0,
                    height: 4.0,
                    rgba: vec![20; 64],
                }),
            },
            None,
        ))
        .expect_err("non-raster adjustment bake must reject");
    assert_eq!(err.code, "E_INVALID");

    // Fractional ApplyCrop with fill_background.
    let err = doc
        .apply_command((
            Command::ApplyCrop {
                x: 0.0,
                y: 0.0,
                width: 2.5,
                height: 2.0,
                rotation: None,
                target_width: None,
                target_height: None,
                delete_cropped_pixels: false,
                fill_background: Some([255, 255, 255, 255]),
            },
            None,
        ))
        .expect_err("fractional ApplyCrop with fill_background must reject");
    assert_eq!(err.code, "E_INVALID");

    // RasterizeLayer without pixels on a parametric layer.
    let err = doc
        .apply_command((
            Command::RasterizeLayer {
                id: "s1".to_string(),
                pixels: None,
            },
            None,
        ))
        .expect_err("RasterizeLayer without pixels must reject on Document");
    assert_eq!(err.code, "E_INVALID");

    assert_eq!(doc.history_version(), before_version);
    assert_eq!(doc.history_cursor(), before_cursor);
    assert_eq!(observable_layer_state(&doc, "r1"), before_r1);
    assert!(
        doc.history
            .view()
            .layers
            .iter()
            .any(|l| l.id == "s1" && matches!(l.layer_type, LayerType::Shape))
    );
}
