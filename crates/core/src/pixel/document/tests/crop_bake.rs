//! Destructive crop (`delete_cropped_pixels`) end to end: the metadata arm and
//! the pixel bake land in ONE history entry, so a single undo restores both.

use crate::pixel::Document;
use crate::protocol::{Command, DocumentVersion};

fn envelope(command: Command) -> (Command, Option<DocumentVersion>) {
    (command, None)
}

fn crop_with(delete_cropped_pixels: bool, fill_background: Option<[u8; 4]>) -> Command {
    Command::ApplyCrop {
        x: 0.0,
        y: 0.0,
        width: 4.0,
        height: 4.0,
        rotation: None,
        target_width: None,
        target_height: None,
        delete_cropped_pixels,
        fill_background,
    }
}

fn crop(delete_cropped_pixels: bool) -> Command {
    crop_with(delete_cropped_pixels, None)
}

fn seeded_store_with(alpha: u8) -> Document {
    let mut reg = Document::new();
    reg.history
        .apply(envelope(Command::AddLayer {
            id: "bg".to_string(),
            name: "bg".to_string(),
            width: 8.0,
            height: 8.0,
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
    let mut pixels = vec![0u8; 8 * 8 * 4];
    let (chunks, _) = pixels.as_chunks_mut::<4>();
    for chunk in chunks {
        chunk[0] = 9;
        chunk[1] = 9;
        chunk[2] = 9;
        chunk[3] = alpha;
    }
    reg.init_layer("bg", 8, 8, pixels);
    // An opened document has a canvas size; the crop entry snapshots it so
    // undo can restore it.
    reg.history.doc_size = Some((8.0, 8.0));
    reg
}

/// A background whose red channel is the pixel column, so a shifted bake is
/// visible in the bytes.
fn seeded_store_gradient() -> Document {
    let mut reg = seeded_store_with(255);
    let mut pixels = reg.layers.get("bg").expect("layer pixels").to_row_major();
    for x in 0..8u32 {
        for y in 0..8u32 {
            pixels[((y * 8 + x) * 4) as usize] = (x * 10) as u8;
        }
    }
    reg.init_layer("bg", 8, 8, pixels);
    reg
}

fn pixel_at(reg: &Document, x: u32, y: u32) -> [u8; 4] {
    let layer = reg.layers.get("bg").expect("layer pixels");
    let at = ((y * layer.width + x) * 4) as usize;
    [
        layer.to_row_major()[at],
        layer.to_row_major()[at + 1],
        layer.to_row_major()[at + 2],
        layer.to_row_major()[at + 3],
    ]
}

#[test]
fn destructive_crop_discards_pixels_outside_the_new_document() {
    let mut reg = seeded_store_with(255);
    reg.apply_command(envelope(crop(true)))
        .expect("crop applies");

    assert_eq!(
        reg.history.doc_size,
        Some((4.0, 4.0)),
        "document shrank to the crop rect"
    );
    assert_eq!(
        pixel_at(&reg, 0, 0),
        [9, 9, 9, 255],
        "pixel inside survives"
    );
    assert_eq!(
        pixel_at(&reg, 3, 3),
        [9, 9, 9, 255],
        "last inside pixel survives"
    );
    let baked = reg.layers.get("bg").expect("baked bg");
    assert_eq!(
        (baked.width, baked.height),
        (4, 4),
        "destructive crop trims bitmap to document bounds"
    );

    let grid = reg.layers.get("bg").expect("layer").grid();
    for ty in 0..grid.tiles_h() {
        for tx in 0..grid.tiles_w() {
            let block = grid.tile_block(tx, ty).expect("tile");
            for lod in 1..=3 {
                assert!(
                    block.mip_initialized(lod),
                    "the crop bake warms tile ({tx},{ty}) lod {lod}"
                );
            }
        }
    }
}

#[test]
fn one_undo_restores_the_metadata_and_the_discarded_pixels() {
    let mut reg = seeded_store_with(255);
    reg.apply_command(envelope(crop(true)))
        .expect("crop applies");
    reg.apply_command(envelope(Command::Undo))
        .expect("undo the crop");

    assert_eq!(
        reg.history.doc_size,
        Some((8.0, 8.0)),
        "undo restores the document size"
    );
    assert_eq!(
        pixel_at(&reg, 5, 5),
        [9, 9, 9, 255],
        "undo restores the pixels the crop discarded"
    );

    reg.apply_command(envelope(Command::Redo))
        .expect("redo the crop");
    assert_eq!(
        reg.history.doc_size,
        Some((4.0, 4.0)),
        "redo re-applies the crop"
    );
    let baked = reg.layers.get("bg").expect("re-baked bg");
    assert_eq!(
        (baked.width, baked.height),
        (4, 4),
        "redo trims bitmap again"
    );
}

#[test]
fn a_non_destructive_crop_keeps_every_pixel() {
    let mut reg = seeded_store_with(255);
    reg.apply_command(envelope(crop(false)))
        .expect("crop applies");

    assert_eq!(
        reg.history.doc_size,
        Some((4.0, 4.0)),
        "the document still shrinks"
    );
    assert_eq!(
        pixel_at(&reg, 5, 5),
        [9, 9, 9, 255],
        "without the flag the pixels stay (non-destructive branch)"
    );
}

#[test]
fn fill_background_is_invisible_under_an_opaque_background() {
    let mut reg = seeded_store_with(255);
    reg.apply_command(envelope(crop_with(false, Some([255, 0, 0, 255]))))
        .expect("crop with fill");

    assert_eq!(
        pixel_at(&reg, 0, 0),
        [9, 9, 9, 255],
        "opaque Background content stays on top of the fill"
    );
    let layer = reg.layers.get("bg").unwrap();
    assert_eq!((layer.width, layer.height), (4, 4), "baked to the new size");
}

#[test]
fn fill_background_shows_through_a_transparent_background() {
    let mut reg = seeded_store_with(0);
    reg.apply_command(envelope(crop_with(false, Some([255, 0, 0, 255]))))
        .expect("crop with fill");

    assert_eq!(
        pixel_at(&reg, 0, 0),
        [255, 0, 0, 255],
        "the fill is what the cropped canvas shows"
    );
}

#[test]
fn undo_restores_the_background_size_and_bytes_after_a_fill() {
    let mut reg = seeded_store_with(0);
    reg.apply_command(envelope(crop_with(false, Some([255, 0, 0, 255]))))
        .expect("crop with fill");
    reg.apply_command(envelope(Command::Undo))
        .expect("undo the fill crop");

    let layer = reg.layers.get("bg").unwrap();
    assert_eq!(
        (layer.width, layer.height),
        (8, 8),
        "undo restores the original bitmap size"
    );
    assert_eq!(
        pixel_at(&reg, 5, 5),
        [9, 9, 9, 0],
        "and the original bytes, not the baked fill"
    );
}

/// A crop that does not start at the page origin keeps the content where it
/// was: the baked background shows the columns the crop took.
#[test]
fn the_fill_bake_keeps_the_content_at_the_cropped_columns() {
    let mut reg = seeded_store_gradient();
    reg.apply_command(envelope(Command::ApplyCrop {
        x: 2.0,
        y: 0.0,
        width: 4.0,
        height: 4.0,
        rotation: None,
        target_width: None,
        target_height: None,
        delete_cropped_pixels: false,
        fill_background: Some([0, 0, 255, 255]),
    }))
    .expect("crop with fill");

    // The crop took the columns 2..6 of the page, so the baked background
    // starts at the red value of column 2.
    assert_eq!(
        pixel_at(&reg, 0, 0),
        [20, 9, 9, 255],
        "the baked background starts at the cropped column"
    );
    assert_eq!(
        pixel_at(&reg, 3, 0),
        [50, 9, 9, 255],
        "and ends at the last cropped column"
    );
}

/// A crop that reaches past the page edge fills the new area with the fill
/// colour instead of smearing the edge of the background.
#[test]
fn the_fill_bake_fills_the_area_past_the_page_edge() {
    let mut reg = seeded_store_gradient();
    reg.apply_command(envelope(Command::ApplyCrop {
        x: -2.0,
        y: 0.0,
        width: 12.0,
        height: 4.0,
        rotation: None,
        target_width: None,
        target_height: None,
        delete_cropped_pixels: false,
        fill_background: Some([0, 0, 255, 255]),
    }))
    .expect("crop with fill");

    let layer = reg.layers.get("bg").unwrap();
    assert_eq!((layer.width, layer.height), (12, 4), "the document grew");
    // The crop starts two columns before the page, so the first two columns
    // of the new document hold the fill colour and the page content follows.
    assert_eq!(
        pixel_at(&reg, 0, 0),
        [0, 0, 255, 255],
        "the area before the page shows the fill colour"
    );
    assert_eq!(
        pixel_at(&reg, 2, 0),
        [0, 9, 9, 255],
        "the page content keeps its place"
    );
    assert_eq!(
        pixel_at(&reg, 9, 0),
        [70, 9, 9, 255],
        "the last page column is at the end of the content"
    );
    assert_eq!(
        pixel_at(&reg, 10, 0),
        [0, 0, 255, 255],
        "the area past the page edge shows the fill colour"
    );
}

#[test]
fn fill_background_creates_a_background_when_missing_and_round_trips_history() {
    let mut reg = Document::new();
    reg.history.doc_size = Some((8.0, 8.0));

    reg.apply_command(envelope(crop_with(false, Some([255, 0, 0, 255]))))
        .expect("crop with fill");

    let store = &reg;
    assert_eq!(store.history.entries.len(), 1, "crop is one history step");
    assert_eq!(store.history.doc_size(), Some((4.0, 4.0)));
    let background = store.history.layers.get(0).expect("created Background");
    assert_eq!(background.name, "Background");
    assert_eq!(background.is_background, Some(true));
    let background_id = background.id.clone();
    let pixels = store
        .layers
        .get(&background_id)
        .expect("created Background pixels");
    assert_eq!((pixels.width, pixels.height), (4, 4));
    assert!(
        pixels
            .to_row_major()
            .as_chunks::<4>()
            .0
            .iter()
            .all(|pixel| *pixel == [255, 0, 0, 255])
    );

    reg.apply_command(envelope(Command::Undo))
        .expect("undo crop");
    let store = &reg;
    assert_eq!(store.history.doc_size(), Some((8.0, 8.0)));
    assert!(store.history.layers.get(0).is_none());

    reg.apply_command(envelope(Command::Redo))
        .expect("redo crop");
    let store = &reg;
    let background = store.history.layers.get(0).expect("restored Background");
    assert_eq!(background.id, background_id);
    let pixels = store
        .layers
        .get(&background_id)
        .expect("restored Background pixels");
    assert_eq!((pixels.width, pixels.height), (4, 4));
    assert!(
        pixels
            .to_row_major()
            .as_chunks::<4>()
            .0
            .iter()
            .all(|pixel| *pixel == [255, 0, 0, 255])
    );
}

#[test]
fn fill_background_with_normal_layers_keeps_pixel_history_after_creation() {
    let mut reg = Document::new();
    let normal_id = "crop-fill-background-2";
    let normal = crate::document::content::PtzLayer {
        id: normal_id.to_string(),
        name: "Normal".to_string(),
        layer_type: crate::document::content::LayerType::Raster,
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
        blend_mode: crate::document::content::BlendMode::Normal,
        transform: crate::document::content::Transform2D {
            x: 0.0,
            y: 0.0,
            scale_x: 1.0,
            scale_y: 1.0,
            rotation: 0.0,
            flip_h: false,
            flip_v: false,
        },
        width: 8.0,
        height: 8.0,
        shape_params: None,
        text_data: None,
    };
    reg.history
        .seed_ptz(crate::document::content::PtzDocumentContent {
            id: "d".into(),
            name: "d".into(),
            width: 0.0,
            height: 0.0,
            layers: vec![normal],
            selection: None,
        });
    let normal_pixels = vec![73; 8 * 8 * 4];
    reg.init_layer(normal_id, 8, 8, normal_pixels.clone());
    reg.history.doc_size = Some((8.0, 8.0));

    reg.apply_command(envelope(crop_with(false, Some([255, 0, 0, 255]))))
        .expect("crop with fill");

    let store = &reg;
    assert_eq!(store.history.entries.len(), 1, "crop is one history step");
    assert_eq!(
        store.history.layers.get(0).expect("normal layer").id,
        normal_id
    );
    let background = store.history.layers.get(1).expect("created Background");
    assert_eq!(background.is_background, Some(true));
    let background_id = background.id.clone();
    assert_eq!(background_id, "crop-fill-background-2-1");
    let pixels = store
        .layers
        .get(&background_id)
        .expect("created Background pixels");
    assert!(
        pixels
            .to_row_major()
            .as_chunks::<4>()
            .0
            .iter()
            .all(|pixel| *pixel == [255, 0, 0, 255])
    );
    assert_eq!(
        store
            .layers
            .get(normal_id)
            .expect("normal pixels")
            .to_row_major(),
        normal_pixels
    );

    reg.write_region(&background_id, 1, 1, 1, 1, vec![0, 0, 255, 255])
        .expect("edit the created Background");
    reg.apply_command(envelope(Command::Undo))
        .expect("undo Background edit");
    assert_eq!(
        &reg.layers[&background_id].to_row_major()[20..24],
        &[255, 0, 0, 255]
    );

    reg.apply_command(envelope(Command::Undo))
        .expect("undo crop");
    let store = &reg;
    assert_eq!(store.history.doc_size(), Some((8.0, 8.0)));
    assert!(store.history.layers.get(1).is_none());
    assert_eq!(
        store.history.layers.get(0).expect("normal layer").id,
        normal_id
    );

    reg.apply_command(envelope(Command::Redo))
        .expect("redo crop");
    reg.apply_command(envelope(Command::Redo))
        .expect("redo Background edit");
    let pixels = &reg.layers[&background_id].to_row_major();
    assert_eq!(&pixels[20..24], &[0, 0, 255, 255]);
}

/// Two same-size fill bakes must keep the layer epoch monotonic: a reset would
/// let a derived cache serve the first crop after the second.
#[test]
fn repeated_same_size_fill_bakes_keep_the_epoch_monotonic() {
    let mut reg = seeded_store_with(255);
    reg.apply_command(envelope(crop_with(true, Some([0, 0, 255, 255]))))
        .expect("first crop with fill");
    let first = reg.get_epoch("bg").expect("epoch after the first bake");
    reg.apply_command(envelope(crop_with(true, Some([0, 0, 255, 255]))))
        .expect("second crop with fill");
    let second = reg.get_epoch("bg").expect("epoch after the second bake");
    assert!(
        second > first,
        "a replacement bake must advance the epoch, not reset it ({first} -> {second})"
    );
}

#[test]
fn destructive_crop_bakes_straightened_and_scaled_raster_to_document_bounds() {
    let mut reg = seeded_store_with(255);
    reg.apply_command(envelope(Command::ApplyCrop {
        x: 1.0,
        y: 1.0,
        width: 6.0,
        height: 6.0,
        rotation: Some(15.0),
        target_width: Some(4.0),
        target_height: Some(4.0),
        delete_cropped_pixels: true,
        fill_background: None,
    }))
    .expect("destructive crop with straighten and target size must succeed");

    assert_eq!(reg.history.doc_size, Some((4.0, 4.0)));
    let layer = reg.history.layers.get(0).expect("bg metadata");
    assert_eq!((layer.width, layer.height), (4.0, 4.0));
    assert_eq!(layer.transform.x, 0.0);
    assert_eq!(layer.transform.y, 0.0);
    assert_eq!(layer.transform.scale_x, 1.0);
    assert_eq!(layer.transform.scale_y, 1.0);
    assert_eq!(layer.transform.rotation, 0.0);
    let store = reg.layers.get("bg").expect("bg pixel store");
    assert_eq!((store.width, store.height), (4, 4));
    assert_eq!(pixel_at(&reg, 2, 2)[3], 255);

    reg.apply_command(envelope(Command::Undo))
        .expect("undo destructive crop");
    assert_eq!(reg.history.doc_size, Some((8.0, 8.0)));
    let store = reg.layers.get("bg").expect("restored pixel store");
    assert_eq!((store.width, store.height), (8, 8));
}

#[test]
fn fill_background_bakes_background_opacity_and_adjustment_over_fill() {
    let mut reg = seeded_store_with(255);
    reg.apply_command(envelope(Command::SetOpacity {
        id: "bg".to_string(),
        opacity: 0.5,
    }))
    .expect("set bg opacity");
    reg.apply_command(envelope(Command::SetAdjustment {
        id: "bg".to_string(),
        adjustment: Some(crate::document::content::BasicAdjustment {
            brightness: 50.0,
            contrast: 0.0,
            saturation: 0.0,
        }),
    }))
    .expect("set bg adjustment");

    reg.apply_command(envelope(crop_with(false, Some([0, 0, 200, 255]))))
        .expect("fill_background must succeed on adjusted semi-transparent Background");

    let layer = reg.history.layers.get(0).expect("bg metadata");
    assert_eq!(layer.opacity, 1.0);
    assert!(layer.basic_adjustment.is_none());
    let px = pixel_at(&reg, 1, 1);
    assert_eq!(px[3], 255, "baked over opaque fill is opaque");
    assert!(
        px[2] > 90 && px[0] > 20,
        "adjusted background blended at 50% over blue fill: {px:?}"
    );

    reg.apply_command(envelope(Command::Undo))
        .expect("undo fill crop");
    let layer = reg.history.layers.get(0).expect("restored bg metadata");
    assert_eq!(layer.opacity, 0.5);
    assert!(layer.basic_adjustment.is_some());
}
