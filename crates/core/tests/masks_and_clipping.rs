// Integration test setup helpers may expect on precondition failures.
#![allow(clippy::expect_used)]

use photrez_core::document::content::{
    BlendMode, LayerType, PtzDocumentContent, PtzLayer, Transform2D,
};
use photrez_core::pixel::Document;
use photrez_core::protocol::{CanvasTransform, Command, TransformPatch};

fn identity() -> Transform2D {
    Transform2D {
        x: 0.0,
        y: 0.0,
        scale_x: 1.0,
        scale_y: 1.0,
        rotation: 0.0,
        flip_h: false,
        flip_v: false,
    }
}

fn seeded_doc() -> Document {
    let mut doc = Document::new();
    doc.add_layer("bg", 8, 8, vec![255; 8 * 8 * 4])
        .expect("seed bg");
    doc.add_layer("top", 8, 8, [255, 0, 0, 255].repeat(64))
        .expect("seed top");
    let make = |id: &str, is_bg: Option<bool>| PtzLayer {
        id: id.into(),
        name: id.into(),
        layer_type: LayerType::Raster,
        visible: true,
        opacity: 1.0,
        locked: false,
        is_background: is_bg,
        lock_transparency: None,
        lock_position: None,
        lock_rotation: None,
        has_adjustments: None,
        basic_adjustment: None,
        resource_id: None,
        blend_mode: BlendMode::Normal,
        transform: identity(),
        width: 8.0,
        height: 8.0,
        shape_params: None,
        text_data: None,
        mask: None,
        clipping_mask: None,
    };
    doc.seed(PtzDocumentContent {
        id: "doc".into(),
        name: "Doc".into(),
        width: 8.0,
        height: 8.0,
        layers: vec![make("top", None), make("bg", Some(true))],
        selection: None,
    })
    .expect("seed");
    doc
}

#[test]
fn add_edit_flags_remove_and_apply_mask_undo_redo_cleanly() {
    let mut doc = seeded_doc();
    let baseline_bytes = doc.history_bytes();

    // Add uniform Reveal All mask -> 0 additional tile bytes.
    doc.apply_command((
        Command::AddLayerMask {
            id: "top".into(),
            default_value: 255,
        },
        None,
    ))
    .expect("add mask");
    assert_eq!(doc.history_bytes(), baseline_bytes);
    assert!(doc.get_mask("top").expect("mask").grid().is_uniform());
    assert_eq!(doc.get_mask("top").expect("mask").grid().byte_size(), 0);

    // Paint mask region -> allocates tile bytes tracked by history_bytes.
    doc.write_mask_region("top", 0, 0, 4, 8, vec![0; 32])
        .expect("paint mask");
    assert!(doc.history_bytes() > baseline_bytes);
    assert_eq!(doc.get_mask("top").expect("mask").pixel_at(0, 0), 0);
    assert_eq!(doc.get_mask("top").expect("mask").pixel_at(7, 7), 255);

    // Undo mask paint restores uniform mask; Redo re-applies painted pixels.
    doc.apply_command((Command::Undo, None))
        .expect("undo paint");
    assert_eq!(doc.get_mask("top").expect("mask").pixel_at(0, 0), 255);
    doc.apply_command((Command::Redo, None))
        .expect("redo paint");
    assert_eq!(doc.get_mask("top").expect("mask").pixel_at(0, 0), 0);

    // Set flags + Undo/Redo.
    doc.apply_command((
        Command::SetLayerMaskFlags {
            id: "top".into(),
            enabled: Some(false),
            inverted: Some(true),
            linked: Some(false),
        },
        None,
    ))
    .expect("set flags");
    let mask_meta = doc.view().layers[0].mask.clone().expect("meta");
    assert!(!mask_meta.enabled && mask_meta.inverted && !mask_meta.linked);
    doc.apply_command((Command::Undo, None))
        .expect("undo flags");
    let mask_meta = doc.view().layers[0].mask.clone().expect("meta");
    assert!(mask_meta.enabled && !mask_meta.inverted && mask_meta.linked);

    // Remove mask + Undo restores exact painted mask pixels.
    doc.apply_command((Command::RemoveLayerMask { id: "top".into() }, None))
        .expect("remove mask");
    assert!(doc.view().layers[0].mask.is_none());
    assert!(doc.get_mask("top").is_none());
    doc.apply_command((Command::Undo, None))
        .expect("undo remove");
    assert!(doc.view().layers[0].mask.is_some());
    assert_eq!(
        doc.get_mask("top").expect("restored mask").pixel_at(0, 0),
        0
    );

    // ApplyLayerMask bakes mask into raster alpha and removes mask in 1 atomic undoable step.
    doc.apply_command((
        Command::ApplyLayerMask {
            id: "top".into(),
            pixels: None,
        },
        None,
    ))
    .expect("apply mask");
    assert!(doc.view().layers[0].mask.is_none());
    assert_eq!(doc.get_layer("top").expect("px").pixel_at(0, 0)[3], 0);
    assert_eq!(doc.get_layer("top").expect("px").pixel_at(7, 7)[3], 255);

    doc.apply_command((Command::Undo, None))
        .expect("undo apply");
    assert!(doc.view().layers[0].mask.is_some());
    assert_eq!(doc.get_layer("top").expect("px").pixel_at(0, 0)[3], 255);
}

#[test]
fn clipping_mask_rejects_background_and_linked_transform_propagates() {
    let mut doc = seeded_doc();
    assert!(
        doc.apply_command((
            Command::SetClippingMask {
                id: "bg".into(),
                clipped: true,
            },
            None,
        ))
        .is_err()
    );
    doc.apply_command((
        Command::SetClippingMask {
            id: "top".into(),
            clipped: true,
        },
        None,
    ))
    .expect("clip top");
    assert!(doc.view().layers[0].is_clipped());

    doc.apply_command((
        Command::AddLayerMask {
            id: "top".into(),
            default_value: 255,
        },
        None,
    ))
    .expect("add mask");

    // Linked transform moves mask with layer.
    doc.apply_command((
        Command::TransformLayer {
            id: "top".into(),
            transform: TransformPatch {
                x: 10.0,
                y: 5.0,
                scale_x: 1.0,
                scale_y: 1.0,
                rotation: 0.0,
                flip_h: None,
                flip_v: None,
            },
        },
        None,
    ))
    .expect("linked transform");
    let m = doc.view().layers[0].mask.as_ref().expect("mask");
    assert_eq!((m.transform.x, m.transform.y), (10.0, 5.0));

    // Unlink mask -> next transform leaves mask at (10, 5).
    doc.apply_command((
        Command::SetLayerMaskFlags {
            id: "top".into(),
            enabled: None,
            inverted: None,
            linked: Some(false),
        },
        None,
    ))
    .expect("unlink");
    doc.apply_command((
        Command::TransformLayer {
            id: "top".into(),
            transform: TransformPatch {
                x: 20.0,
                y: 15.0,
                scale_x: 1.0,
                scale_y: 1.0,
                rotation: 0.0,
                flip_h: None,
                flip_v: None,
            },
        },
        None,
    ))
    .expect("unlinked transform");
    let m = doc.view().layers[0].mask.as_ref().expect("mask");
    assert_eq!((m.transform.x, m.transform.y), (10.0, 5.0));
}

#[test]
fn duplicate_crop_and_transform_canvas_preserve_masks_and_undo() {
    let mut doc = seeded_doc();
    doc.apply_command((
        Command::AddLayerMask {
            id: "top".into(),
            default_value: 255,
        },
        None,
    ))
    .expect("add mask");
    doc.write_mask_region("top", 0, 0, 2, 2, vec![10, 20, 30, 40])
        .expect("paint mask");

    // Duplicate clones COW mask state.
    doc.apply_command((
        Command::DuplicateLayer {
            id: "top".into(),
            new_id: "top-copy".into(),
        },
        None,
    ))
    .expect("dup");
    assert_eq!(
        doc.get_mask("top-copy").expect("copy mask").pixel_at(1, 0),
        20
    );

    // TransformCanvas remaps mask grid and Undo restores it.
    doc.apply_command((
        Command::TransformCanvas {
            op: CanvasTransform::FlipHorizontal,
        },
        None,
    ))
    .expect("flip canvas");
    assert_eq!(doc.get_mask("top").expect("flipped").pixel_at(7, 0), 10);
    doc.apply_command((Command::Undo, None)).expect("undo flip");
    assert_eq!(doc.get_mask("top").expect("restored").pixel_at(0, 0), 10);

    // Destructive ApplyCrop crops mask grid and Undo restores it.
    doc.apply_command((
        Command::ApplyCrop {
            x: 1.0,
            y: 0.0,
            width: 4.0,
            height: 4.0,
            rotation: None,
            target_width: None,
            target_height: None,
            delete_cropped_pixels: true,
            fill_background: None,
        },
        None,
    ))
    .expect("apply crop");
    assert_eq!(doc.get_mask("top").expect("cropped").pixel_at(0, 0), 20);
    doc.apply_command((Command::Undo, None)).expect("undo crop");
    assert_eq!(doc.get_mask("top").expect("restored").pixel_at(0, 0), 10);
}

#[test]
fn linked_mask_pivots_around_layer_center_on_rotation_and_scale() {
    let mut doc = Document::new();
    doc.add_layer("small", 4, 4, vec![255; 4 * 4 * 4])
        .expect("seed small");
    doc.seed(PtzDocumentContent {
        id: "doc1".into(),
        name: "Pivot".into(),
        width: 8.0,
        height: 8.0,
        layers: vec![PtzLayer {
            id: "small".into(),
            name: "Small".into(),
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
            resource_id: Some(1),
            blend_mode: BlendMode::Normal,
            transform: identity(),
            width: 4.0,
            height: 4.0,
            shape_params: None,
            text_data: None,
            mask: None,
            clipping_mask: None,
        }],
        selection: None,
    })
    .expect("seed");
    doc.apply_command((
        Command::AddLayerMask {
            id: "small".into(),
            default_value: 255,
        },
        None,
    ))
    .expect("add mask");
    doc.write_mask_region("small", 0, 0, 1, 1, vec![0])
        .expect("hide (0,0)");
    doc.apply_command((
        Command::TransformLayer {
            id: "small".into(),
            transform: TransformPatch {
                x: 0.0,
                y: 0.0,
                scale_x: 1.0,
                scale_y: 1.0,
                rotation: 90.0,
                flip_h: None,
                flip_v: None,
            },
        },
        None,
    ))
    .expect("rotate 90");
    let view = doc.view();
    let meta = view.layers[0].mask.as_ref().expect("mask");
    let grid = doc.get_mask("small").expect("grid").grid();
    assert_eq!(
        photrez_core::render::compositor::sample_mask_at_doc_point(
            meta,
            Some(grid),
            false,
            3.5,
            0.5
        ),
        0
    );
}

#[test]
fn fractional_crop_preserves_bilinear_mask_and_canvas_flip_rejects_overflow() {
    let mut doc = seeded_doc();
    doc.apply_command((
        Command::AddLayerMask {
            id: "top".into(),
            default_value: 255,
        },
        None,
    ))
    .expect("add mask");
    doc.write_mask_region("top", 0, 0, 1, 8, vec![0; 8])
        .expect("hide col 0");

    doc.apply_command((
        Command::ApplyCrop {
            x: 0.25,
            y: 0.0,
            width: 4.0,
            height: 4.0,
            rotation: None,
            target_width: None,
            target_height: None,
            delete_cropped_pixels: true,
            fill_background: None,
        },
        None,
    ))
    .expect("fractional crop");
    let view = doc.view();
    let meta = view.layers[0].mask.as_ref().expect("mask");
    let grid = doc.get_mask("top").expect("grid").grid();
    assert_eq!(
        photrez_core::render::compositor::sample_mask_at_doc_point(
            meta,
            Some(grid),
            false,
            0.5,
            0.5
        ),
        64
    );

    doc.apply_command((Command::Undo, None)).expect("undo");
    doc.apply_command((
        Command::TransformLayer {
            id: "top".into(),
            transform: TransformPatch {
                x: 1e308,
                y: 0.0,
                scale_x: 1.0,
                scale_y: 1.0,
                rotation: 0.0,
                flip_h: None,
                flip_v: None,
            },
        },
        None,
    ))
    .expect("move extreme");
    doc.apply_command((
        Command::SetLayerMaskFlags {
            id: "top".into(),
            enabled: None,
            inverted: None,
            linked: Some(false),
        },
        None,
    ))
    .expect("unlink");
    doc.apply_command((
        Command::TransformLayer {
            id: "top".into(),
            transform: TransformPatch {
                x: 0.0,
                y: 0.0,
                scale_x: 1.0,
                scale_y: 1.0,
                rotation: 0.0,
                flip_h: None,
                flip_v: None,
            },
        },
        None,
    ))
    .expect("move back");
    assert!(
        doc.apply_command((
            Command::TransformCanvas {
                op: CanvasTransform::FlipHorizontal,
            },
            None,
        ))
        .is_err()
    );
}

#[test]
fn merge_down_and_merge_selected_reject_splitting_clipping_runs() {
    let mut doc = seeded_doc();
    doc.add_layer("top2", 8, 8, vec![128; 8 * 8 * 4])
        .expect("seed top2");
    doc.apply_command((
        Command::AddLayer {
            id: "top2".into(),
            name: "Top2".into(),
            width: 8.0,
            height: 8.0,
            index: 0,
            x: None,
            y: None,
            layer_type: None,
            shape_params: None,
            text_data: None,
        },
        None,
    ))
    .expect("add top2");
    doc.apply_command((
        Command::SetClippingMask {
            id: "top".into(),
            clipped: true,
        },
        None,
    ))
    .expect("clip top");
    doc.apply_command((
        Command::SetClippingMask {
            id: "top2".into(),
            clipped: true,
        },
        None,
    ))
    .expect("clip top2");

    assert!(
        doc.apply_command((
            Command::MergeDown {
                id: "top2".into(),
                merged_id: "m1".into(),
                bounds: None,
            },
            None,
        ))
        .is_err()
    );
    assert!(
        doc.apply_command((
            Command::MergeSelected {
                ids: vec!["top2".into(), "top".into()],
                merged_id: "m2".into(),
                bounds: None,
            },
            None,
        ))
        .is_err()
    );
    doc.apply_command((
        Command::MergeSelected {
            ids: vec!["top2".into(), "top".into(), "bg".into()],
            merged_id: "m3".into(),
            bounds: None,
        },
        None,
    ))
    .expect("full clipping run merges cleanly");
}

#[test]
fn apply_layer_mask_validates_pixels_uses_bilinear_and_survives_history_cap() {
    let mut doc = seeded_doc();
    doc.apply_command((
        Command::AddLayerMask {
            id: "top".into(),
            default_value: 255,
        },
        None,
    ))
    .expect("add mask");
    doc.write_mask_region("top", 0, 0, 8, 8, vec![128; 64])
        .expect("paint mask 128");

    assert!(
        doc.apply_command((
            Command::ApplyLayerMask {
                id: "top".into(),
                pixels: Some(photrez_core::protocol::RasterizePixels {
                    width: 8.0,
                    height: 8.0,
                    rgba: Vec::new(),
                }),
            },
            None,
        ))
        .is_err()
    );
    assert!(doc.view().layers[0].mask.is_some());
    assert!(doc.get_mask("top").is_some());

    // Push 55 pixel-bearing mask edits to hit the 50-entry retention cap before baking.
    for step in 0..55u8 {
        doc.write_mask_region("top", 0, 0, 1, 1, vec![100 + (step % 50)])
            .expect("paint step");
    }
    doc.write_mask_region("top", 0, 0, 1, 1, vec![128])
        .expect("set 128");
    doc.apply_command((
        Command::ApplyLayerMask {
            id: "top".into(),
            pixels: None,
        },
        None,
    ))
    .expect("apply mask at cap");
    assert_eq!(doc.get_layer("top").expect("top").to_row_major()[3], 128);
    doc.apply_command((Command::Undo, None))
        .expect("undo apply mask at cap");
    assert!(doc.get_mask("top").is_some());
    assert_eq!(doc.get_layer("top").expect("top").to_row_major()[3], 255);
}

#[test]
fn duplicate_and_transform_masked_layer_coalesces_into_one_undo_step() {
    let mut doc = seeded_doc();
    doc.apply_command((
        Command::AddLayerMask {
            id: "top".into(),
            default_value: 255,
        },
        None,
    ))
    .expect("add mask");
    doc.write_mask_region("top", 0, 0, 1, 1, vec![42])
        .expect("paint mask");

    doc.apply_command((
        Command::DuplicateLayer {
            id: "top".into(),
            new_id: "top-dup".into(),
        },
        None,
    ))
    .expect("duplicate");
    doc.apply_command((
        Command::TransformLayer {
            id: "top-dup".into(),
            transform: TransformPatch {
                x: 3.0,
                y: 2.0,
                scale_x: 1.0,
                scale_y: 1.0,
                rotation: 0.0,
                flip_h: None,
                flip_v: None,
            },
        },
        None,
    ))
    .expect("transform duplicate");
    assert!(doc.coalesce_last_native_entry());

    doc.apply_command((Command::Undo, None))
        .expect("single undo removes duplicate");
    assert!(doc.view().layers.iter().all(|l| l.id != "top-dup"));
    assert!(doc.get_mask("top-dup").is_none());

    doc.apply_command((Command::Redo, None))
        .expect("single redo restores duplicate and mask");
    let dup = doc
        .view()
        .layers
        .iter()
        .find(|l| l.id == "top-dup")
        .expect("restored dup");
    assert_eq!((dup.transform.x, dup.transform.y), (3.0, 2.0));
    assert_eq!(
        doc.get_mask("top-dup")
            .expect("restored mask")
            .pixel_at(0, 0),
        42
    );
}

#[test]
fn stroked_shape_pivot_and_negative_scale_mirror_keep_linked_mask_aligned() {
    use photrez_core::document::layer_params::{ShapeParams, ShapeStroke};

    let mut doc = Document::new();
    doc.seed(PtzDocumentContent {
        id: "doc1".into(),
        name: "Shape".into(),
        width: 8.0,
        height: 8.0,
        layers: vec![PtzLayer {
            id: "shape".into(),
            name: "Shape".into(),
            layer_type: LayerType::Shape,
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
            transform: identity(),
            width: 4.0,
            height: 4.0,
            shape_params: Some(ShapeParams {
                width: 4.0,
                height: 4.0,
                stroke: ShapeStroke {
                    color: "#000000".into(),
                    width: 1.0,
                    enabled: true,
                },
                ..ShapeParams::default()
            }),
            text_data: None,
            mask: None,
            clipping_mask: None,
        }],
        selection: None,
    })
    .expect("seed");
    doc.apply_command((
        Command::AddLayerMask {
            id: "shape".into(),
            default_value: 255,
        },
        None,
    ))
    .expect("add mask");
    doc.write_mask_region("shape", 1, 1, 1, 1, vec![0])
        .expect("hide (1,1)");
    doc.apply_command((
        Command::TransformLayer {
            id: "shape".into(),
            transform: TransformPatch {
                x: 0.0,
                y: 0.0,
                scale_x: 1.0,
                scale_y: 1.0,
                rotation: 90.0,
                flip_h: None,
                flip_v: None,
            },
        },
        None,
    ))
    .expect("rotate stroked shape");
    let view = doc.view();
    let meta = view.layers[0].mask.as_ref().expect("mask");
    let grid = doc.get_mask("shape").expect("grid").grid();
    assert_eq!(
        photrez_core::render::compositor::sample_mask_at_doc_point(
            meta,
            Some(grid),
            false,
            4.5,
            1.5
        ),
        0
    );

    // Negative scale_x mirrors the linked mask without changing flip_h on the layer.
    let mut mirror_doc = seeded_doc();
    mirror_doc
        .apply_command((
            Command::AddLayerMask {
                id: "top".into(),
                default_value: 255,
            },
            None,
        ))
        .expect("add mask");
    mirror_doc
        .write_mask_region("top", 0, 0, 1, 8, vec![0; 8])
        .expect("hide col 0");
    mirror_doc
        .apply_command((
            Command::TransformLayer {
                id: "top".into(),
                transform: TransformPatch {
                    x: 0.0,
                    y: 0.0,
                    scale_x: -1.0,
                    scale_y: 1.0,
                    rotation: 0.0,
                    flip_h: None,
                    flip_v: None,
                },
            },
            None,
        ))
        .expect("negative scale mirror");
    let mview = mirror_doc.view();
    let mmeta = mview.layers[0].mask.as_ref().expect("mask");
    let mgrid = mirror_doc.get_mask("top").expect("grid").grid();
    assert_eq!(
        photrez_core::render::compositor::sample_mask_at_doc_point(
            mmeta,
            Some(mgrid),
            false,
            7.5,
            0.5
        ),
        0
    );
}

#[test]
fn set_text_geometry_moves_and_scales_linked_mask_from_corner_and_left_edge() {
    use photrez_core::document::layer_params::{TextBoxMode, TextData};

    let base_text = TextData {
        content: "Hi".into(),
        box_mode: TextBoxMode::Area,
        box_width: 10.0,
        box_height: 10.0,
        ..TextData::default()
    };
    let mut doc = Document::new();
    doc.seed(PtzDocumentContent {
        id: "doc1".into(),
        name: "Text".into(),
        width: 40.0,
        height: 40.0,
        layers: vec![PtzLayer {
            id: "txt".into(),
            name: "Txt".into(),
            layer_type: LayerType::Text,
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
                x: 10.0,
                y: 10.0,
                scale_x: 1.0,
                scale_y: 1.0,
                rotation: 0.0,
                flip_h: false,
                flip_v: false,
            },
            width: 10.0,
            height: 10.0,
            shape_params: None,
            text_data: Some(base_text.clone()),
            mask: None,
            clipping_mask: None,
        }],
        selection: None,
    })
    .expect("seed");
    doc.apply_command((
        Command::AddLayerMask {
            id: "txt".into(),
            default_value: 255,
        },
        None,
    ))
    .expect("add mask");
    doc.write_mask_region("txt", 10, 10, 5, 10, vec![0; 50])
        .expect("hide left half of text");

    // Corner resize: 10x10 -> 20x20 pinned at (10, 10).
    let mut corner_text = base_text.clone();
    corner_text.box_width = 20.0;
    corner_text.box_height = 20.0;
    doc.apply_command((
        Command::SetTextGeometry {
            id: "txt".into(),
            text_data: corner_text,
            transform: TransformPatch {
                x: 10.0,
                y: 10.0,
                scale_x: 1.0,
                scale_y: 1.0,
                rotation: 0.0,
                flip_h: None,
                flip_v: None,
            },
        },
        None,
    ))
    .expect("corner resize");
    let view = doc.view();
    let meta = view.layers[0].mask.as_ref().expect("mask");
    let grid = doc.get_mask("txt").expect("grid").grid();
    assert_eq!(
        photrez_core::render::compositor::sample_mask_at_doc_point(
            meta,
            Some(grid),
            false,
            18.5,
            15.0
        ),
        0
    );
    assert_eq!(
        photrez_core::render::compositor::sample_mask_at_doc_point(
            meta,
            Some(grid),
            false,
            19.5,
            15.0
        ),
        64
    );
    assert_eq!(
        photrez_core::render::compositor::sample_mask_at_doc_point(
            meta,
            Some(grid),
            false,
            21.5,
            15.0
        ),
        255
    );

    // Left-edge resize: undo back to [10..20], widen left edge to [0..20].
    doc.apply_command((Command::Undo, None)).expect("undo");
    let mut left_text = base_text;
    left_text.box_width = 20.0;
    left_text.box_height = 10.0;
    doc.apply_command((
        Command::SetTextGeometry {
            id: "txt".into(),
            text_data: left_text,
            transform: TransformPatch {
                x: 0.0,
                y: 10.0,
                scale_x: 1.0,
                scale_y: 1.0,
                rotation: 0.0,
                flip_h: None,
                flip_v: None,
            },
        },
        None,
    ))
    .expect("left-edge resize");
    let view2 = doc.view();
    let meta2 = view2.layers[0].mask.as_ref().expect("mask");
    let grid2 = doc.get_mask("txt").expect("grid").grid();
    assert_eq!(
        photrez_core::render::compositor::sample_mask_at_doc_point(
            meta2,
            Some(grid2),
            false,
            1.0,
            15.0
        ),
        0
    );
    assert_eq!(
        photrez_core::render::compositor::sample_mask_at_doc_point(
            meta2,
            Some(grid2),
            false,
            15.0,
            15.0
        ),
        255
    );
}
