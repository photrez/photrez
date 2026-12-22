//! Whole-canvas rotate/flip: metadata and the Background pixel remap land in
//! ONE history entry, so one undo restores both.

use crate::pixel::Document;
use crate::protocol::{Command, DocumentVersion};
use crate::wire::command::CanvasTransform;

fn envelope(command: Command) -> (Command, Option<DocumentVersion>) {
    (command, None)
}

fn seeded(width: u32, height: u32) -> Document {
    let mut reg = Document::new();
    reg.history
        .apply(envelope(Command::AddLayer {
            id: "bg".to_string(),
            name: "bg".to_string(),
            width: f64::from(width),
            height: f64::from(height),
            index: 0,
            x: Some(0.0),
            y: Some(0.0),
            layer_type: None,
            shape_params: None,
            text_data: None,
        }))
        .expect("add layer");
    reg.history
        .apply(envelope(Command::SetBackgroundFlag {
            id: "bg".to_string(),
        }))
        .expect("mark background");
    let mut pixels = vec![0u8; (width * height * 4) as usize];
    for y in 0..height {
        for x in 0..width {
            let at = ((y * width + x) * 4) as usize;
            pixels[at] = (x * 10) as u8;
            pixels[at + 1] = (y * 10) as u8;
            pixels[at + 2] = 7;
            pixels[at + 3] = 255;
        }
    }
    reg.init_layer("bg", width, height, pixels);
    reg.history.doc_size = Some((f64::from(width), f64::from(height)));
    reg
}

fn pixel_at(reg: &Document, x: u32, y: u32) -> [u8; 4] {
    let layer = reg.layers.get("bg").expect("layer pixels");
    let bytes = layer.to_row_major();
    let at = ((y * layer.width + x) * 4) as usize;
    [bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]]
}

#[test]
fn rotating_the_canvas_remaps_the_background_losslessly_and_undoes() {
    let mut reg = seeded(4, 2);
    reg.apply_command(envelope(Command::TransformCanvas {
        op: CanvasTransform::Rotate90Cw,
    }))
    .expect("rotate");

    assert_eq!(reg.history.doc_size, Some((2.0, 4.0)));
    let layer = reg.layers.get("bg").expect("layer");
    assert_eq!((layer.width, layer.height), (2, 4));
    // CW maps old (x, y) to (H - 1 - y, x): old (1, 0) lands at (1, 1).
    assert_eq!(pixel_at(&reg, 1, 1), [10, 0, 7, 255]);
    assert_eq!(pixel_at(&reg, 0, 0), [0, 10, 7, 255]);
    let grid = layer.grid();
    for ty in 0..grid.tiles_h() {
        for tx in 0..grid.tiles_w() {
            let block = grid.tile_block(tx, ty).expect("tile");
            for lod in 1..=3 {
                assert!(
                    block.mip_initialized(lod),
                    "the rotate bake warms tile ({tx},{ty}) lod {lod}"
                );
            }
        }
    }

    reg.apply_command(envelope(Command::Undo)).expect("undo");
    assert_eq!(reg.history.doc_size, Some((4.0, 2.0)));
    let layer = reg.layers.get("bg").expect("layer");
    assert_eq!((layer.width, layer.height), (4, 2));
    assert_eq!(pixel_at(&reg, 1, 0), [10, 0, 7, 255]);

    reg.apply_command(envelope(Command::Redo)).expect("redo");
    assert_eq!(reg.history.doc_size, Some((2.0, 4.0)));
    assert_eq!(pixel_at(&reg, 1, 1), [10, 0, 7, 255]);
}

#[test]
fn an_installed_remap_is_consumed_by_the_bake() {
    let mut reg = seeded(4, 2);
    let epoch = reg.get_layer("bg").expect("layer").epoch();
    let before = reg.get_layer("bg").expect("layer").current_state();
    let after = Document::remap_canvas_state(&before, CanvasTransform::Rotate90Cw).expect("remap");
    let after_ptr = std::sync::Arc::as_ptr(&after);
    reg.install_canvas_transform("bg", epoch, after);
    reg.apply_command(envelope(Command::TransformCanvas {
        op: CanvasTransform::Rotate90Cw,
    }))
    .expect("rotate");
    let current = reg.get_layer("bg").expect("layer").current_state();
    assert_eq!(
        std::sync::Arc::as_ptr(&current),
        after_ptr,
        "the bake re-anchors to the prepared state"
    );
}

#[test]
fn flipping_the_canvas_mirrors_the_background_horizontally() {
    let mut reg = seeded(4, 2);
    reg.apply_command(envelope(Command::TransformCanvas {
        op: CanvasTransform::FlipHorizontal,
    }))
    .expect("flip");

    assert_eq!(reg.history.doc_size, Some((4.0, 2.0)));
    assert_eq!(pixel_at(&reg, 3, 0), [0, 0, 7, 255]);
    assert_eq!(pixel_at(&reg, 0, 0), [30, 0, 7, 255]);
}
