//! `applyBasicAdjustment` end to end: the metadata arm and the baked pixel
//! land in ONE history entry, so a single undo restores both.

use crate::document::content::BasicAdjustment;
use crate::pixel::Document;
use crate::protocol::{Command, DocumentVersion};
use crate::wire::command::RasterizePixels;

fn envelope(command: Command) -> (Command, Option<DocumentVersion>) {
    (command, None)
}

fn seeded_store_with(pixels: &[u8]) -> Document {
    let mut reg = Document::new();
    reg.history
        .apply(envelope(Command::AddLayer {
            id: "layer-1".to_string(),
            name: "layer-1".to_string(),
            width: 2.0,
            height: 1.0,
            index: 0,
            x: Some(0.0),
            y: Some(0.0),
            layer_type: None,
            shape_params: None,
            text_data: None,
        }))
        .expect("add layer");
    reg.init_layer("layer-1", 2, 1, pixels.to_vec());
    reg.history
        .apply(envelope(Command::SetAdjustment {
            id: "layer-1".to_string(),
            adjustment: Some(BasicAdjustment {
                brightness: 25.0,
                contrast: 0.0,
                saturation: 0.0,
            }),
        }))
        .expect("adjustment set");
    reg
}

const PRE_BAKE: [u8; 8] = [10, 20, 30, 40, 50, 60, 70, 80];
const BAKED: [u8; 8] = [90, 200, 255, 255, 100, 220, 255, 255];

#[test]
fn baked_adjustment_replaces_canonical_pixels_and_one_undo_restores_both() {
    let mut reg = seeded_store_with(&PRE_BAKE);
    reg.apply_command(envelope(Command::ApplyBasicAdjustment {
        id: "layer-1".to_string(),
        pixels: Some(RasterizePixels {
            width: 2.0,
            height: 1.0,
            rgba: BAKED.to_vec(),
        }),
    }))
    .expect("apply adjustment");

    {
        let layer = &reg.layers["layer-1"];
        assert_eq!(
            layer.to_row_major(),
            BAKED,
            "the bake replaces the canonical buffer"
        );
        let grid = layer.grid();
        for ty in 0..grid.tiles_h() {
            for tx in 0..grid.tiles_w() {
                let block = grid.tile_block(tx, ty).expect("tile");
                for lod in 1..=3 {
                    assert!(
                        block.mip_initialized(lod),
                        "the adjustment bake warms tile ({tx},{ty}) lod {lod}"
                    );
                }
            }
        }
    }
    {
        let metas = &reg.history.view().layers;
        assert!(
            metas[0].basic_adjustment.is_none(),
            "bake drops the metadata"
        );
        assert_eq!(metas[0].has_adjustments, Some(false));
    }

    reg.apply_command(envelope(Command::Undo))
        .expect("undo the bake");

    let layer = &reg.layers["layer-1"];
    assert_eq!(
        layer.to_row_major(),
        PRE_BAKE,
        "one undo restores the pre-bake pixels"
    );
    let metas = &reg.history.view().layers;
    assert!(
        metas[0].basic_adjustment.is_some(),
        "one undo restores the adjustment metadata too"
    );
}

#[test]
fn a_bake_after_history_trimming_still_undoes_its_own_pixels() {
    let mut reg = seeded_store_with(&PRE_BAKE);
    let cap = reg.history.max_entries;
    for index in 0..cap {
        reg.history
            .apply(envelope(Command::Rename {
                id: "layer-1".to_string(),
                name: format!("Layer {index}"),
            }))
            .expect("rename");
    }
    reg.apply_command(envelope(Command::ApplyBasicAdjustment {
        id: "layer-1".to_string(),
        pixels: Some(RasterizePixels {
            width: 2.0,
            height: 1.0,
            rgba: BAKED.to_vec(),
        }),
    }))
    .expect("apply adjustment");
    assert_eq!(reg.layers["layer-1"].to_row_major(), BAKED);

    reg.apply_command(envelope(Command::Undo))
        .expect("undo the bake");

    assert_eq!(
        reg.layers["layer-1"].to_row_major(),
        PRE_BAKE,
        "undo must restore the pixels of the trimmed bake entry"
    );
    assert!(reg.history.view().layers[0].basic_adjustment.is_some());
}

#[test]
fn apply_basic_adjustment_with_zero_adjustment_drops_metadata_without_touching_pixels() {
    let mut reg = seeded_store_with(&PRE_BAKE);
    {
        reg.history
            .apply(envelope(Command::SetAdjustment {
                id: "layer-1".to_string(),
                adjustment: Some(BasicAdjustment {
                    brightness: 0.0,
                    contrast: 0.0,
                    saturation: 0.0,
                }),
            }))
            .expect("zero adjustment set");
    }
    reg.apply_command(envelope(Command::ApplyBasicAdjustment {
        id: "layer-1".to_string(),
        pixels: None,
    }))
    .expect("apply zero adjustment");
    let layer = &reg.layers["layer-1"];
    assert_eq!(
        layer.to_row_major(),
        PRE_BAKE,
        "a zero-adjustment bake writes no pixels"
    );
    let metas = &reg.history.view().layers;
    assert!(metas[0].basic_adjustment.is_none());
    assert_eq!(metas[0].has_adjustments, Some(false));
}
