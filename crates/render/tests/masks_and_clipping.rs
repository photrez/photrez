use std::collections::HashMap;

use photrez_document::content::{
    BlendMode, LayerMaskMeta, LayerType, PtzDocumentContent, PtzLayer, ShapeFill, ShapeFillKind,
    ShapeKind, ShapeParams, ShapeStroke, TextAlign, TextBoxMode, TextData, TextFontStyle,
    TextStroke, TextStrokeAlign, Transform2D,
};
use photrez_raster::mask::MaskGrid;
use photrez_render::compositor::{
    CompositeRegion, composite_layers, composite_layers_in_region_with_font_data,
};
use photrez_render::{RenderInput, RenderLayerMask, RenderLayerPixels};

struct MapInput {
    pixels: HashMap<String, (u32, u32, Vec<u8>)>,
    masks: HashMap<String, MaskGrid>,
}

impl RenderInput for MapInput {
    fn layer_pixels(&self, layer_id: &str) -> Option<RenderLayerPixels<'_>> {
        let (width, height, pixels) = self.pixels.get(layer_id)?;
        Some(RenderLayerPixels {
            width: *width,
            height: *height,
            pixels,
        })
    }

    fn layer_mask(&self, layer_id: &str) -> Option<RenderLayerMask<'_>> {
        let grid = self.masks.get(layer_id)?;
        Some(RenderLayerMask { grid })
    }
}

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

fn solid(w: u32, h: u32, rgba: [u8; 4]) -> Vec<u8> {
    rgba.repeat(w as usize * h as usize)
}

fn raster_layer(id: &str, w: u32, h: u32) -> PtzLayer {
    PtzLayer {
        id: id.to_owned(),
        name: id.to_owned(),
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
        resource_id: None,
        blend_mode: BlendMode::Normal,
        transform: identity(),
        width: f64::from(w),
        height: f64::from(h),
        shape_params: None,
        text_data: None,
        mask: None,
        clipping_mask: None,
    }
}

fn mask_meta(w: u32, h: u32, default_value: u8, enabled: bool, inverted: bool) -> LayerMaskMeta {
    LayerMaskMeta {
        enabled,
        inverted,
        linked: true,
        default_value,
        width: w,
        height: h,
        transform: identity(),
    }
}

#[test]
fn raster_mask_supports_reveal_hide_painted_inverted_and_disabled() {
    let mut input = MapInput {
        pixels: HashMap::new(),
        masks: HashMap::new(),
    };
    input
        .pixels
        .insert("l1".into(), (4, 2, solid(4, 2, [255, 0, 0, 255])));
    let mut grid = MaskGrid::new(4, 2, 255);
    assert!(grid.write_region(0, 0, 2, 2, &[0, 0, 0, 0]));
    input.masks.insert("l1".into(), grid);

    // Painted mask: left half hidden, right half revealed.
    let mut layer = raster_layer("l1", 4, 2);
    layer.mask = Some(mask_meta(4, 2, 255, true, false));
    let doc = PtzDocumentContent {
        id: "d".into(),
        name: "d".into(),
        width: 4.0,
        height: 2.0,
        layers: vec![layer.clone()],
        selection: None,
    };
    let out = composite_layers(&doc, &input).expect("composite");
    assert_eq!(&out.pixels[0..4], &[0, 0, 0, 0]);
    assert_eq!(&out.pixels[8..12], &[255, 0, 0, 255]);

    // Inverted mask: left half revealed, right half hidden.
    layer.mask = Some(mask_meta(4, 2, 255, true, true));
    let inv = composite_layers(
        &PtzDocumentContent {
            layers: vec![layer.clone()],
            ..doc.clone()
        },
        &input,
    )
    .expect("composite inv");
    assert_eq!(&inv.pixels[0..4], &[255, 0, 0, 255]);
    assert_eq!(&inv.pixels[8..12], &[0, 0, 0, 0]);

    // Disabled mask: all pixels revealed.
    layer.mask = Some(mask_meta(4, 2, 255, false, false));
    let dis = composite_layers(
        &PtzDocumentContent {
            layers: vec![layer.clone()],
            ..doc.clone()
        },
        &input,
    )
    .expect("composite dis");
    assert_eq!(&dis.pixels[0..4], &[255, 0, 0, 255]);
    assert_eq!(&dis.pixels[8..12], &[255, 0, 0, 255]);

    // Uniform Hide All mask (no grid entry): all transparent.
    input.masks.clear();
    layer.mask = Some(mask_meta(4, 2, 0, true, false));
    let hidden = composite_layers(
        &PtzDocumentContent {
            layers: vec![layer],
            ..doc
        },
        &input,
    )
    .expect("composite hidden");
    assert!(hidden.pixels.iter().all(|&b| b == 0));
}

#[test]
fn shape_and_text_layers_honor_layer_masks() {
    let mut input = MapInput {
        pixels: HashMap::new(),
        masks: HashMap::new(),
    };
    let mut grid = MaskGrid::new(16, 16, 0);
    assert!(grid.write_region(8, 0, 8, 16, &[255; 128]));
    input.masks.insert("shape".into(), grid.clone());
    input.masks.insert("text".into(), grid);

    let mut shape = raster_layer("shape", 16, 16);
    shape.layer_type = LayerType::Shape;
    shape.shape_params = Some(ShapeParams {
        kind: ShapeKind::Rect,
        width: 16.0,
        height: 16.0,
        radius: 0.0,
        fill: ShapeFill {
            kind: ShapeFillKind::Solid,
            color: "#00ff00".into(),
            gradient: None,
        },
        stroke: ShapeStroke {
            enabled: false,
            color: "#000000".into(),
            width: 0.0,
        },
        arrow_head: false,
    });
    shape.mask = Some(mask_meta(16, 16, 0, true, false));

    let doc = PtzDocumentContent {
        id: "d".into(),
        name: "d".into(),
        width: 16.0,
        height: 16.0,
        layers: vec![shape],
        selection: None,
    };
    let out = composite_layers(&doc, &input).expect("composite shape");
    // Left half masked out, right half opaque green.
    assert_eq!(&out.pixels[0..4], &[0, 0, 0, 0]);
    let right_px = (8 * 16 + 12) * 4;
    assert_eq!(&out.pixels[right_px..right_px + 4], &[0, 255, 0, 255]);

    // Text layer with Hide All mask yields zero alpha everywhere.
    let mut text = raster_layer("text", 16, 16);
    text.layer_type = LayerType::Text;
    text.text_data = Some(TextData {
        content: "A".into(),
        font_family: "Inter".into(),
        font_size: 12.0,
        font_weight: 400.0,
        font_style: TextFontStyle::Normal,
        color: "#ffffff".into(),
        align: TextAlign::Left,
        line_height: 1.2,
        letter_spacing: 0.0,
        box_mode: TextBoxMode::Point,
        box_width: 16.0,
        box_height: 16.0,
        stroke: TextStroke {
            width: 0.0,
            color: "#000000".into(),
            align: Some(TextStrokeAlign::Center),
        },
        underline: Some(false),
        strikethrough: Some(false),
        uppercase: Some(false),
    });
    text.mask = Some(mask_meta(16, 16, 0, true, false));
    input.masks.remove("text");
    let text_out = composite_layers(
        &PtzDocumentContent {
            layers: vec![text],
            ..doc
        },
        &input,
    )
    .expect("composite text");
    assert!(text_out.pixels.iter().all(|&b| b == 0));
}

#[test]
fn clipping_mask_runs_blend_modes_hidden_base_orphan_and_region_parity() {
    let mut input = MapInput {
        pixels: HashMap::new(),
        masks: HashMap::new(),
    };
    // Base covers left half (x=0..2), transparent on right half (x=2..4).
    let mut base_px = vec![0u8; 4 * 4 * 4];
    for y in 0..4 {
        for x in 0..2 {
            let i = (y * 4 + x) * 4;
            base_px[i..i + 4].copy_from_slice(&[200, 200, 200, 255]);
        }
    }
    input.pixels.insert("base".into(), (4, 4, base_px));
    input
        .pixels
        .insert("clip1".into(), (4, 4, solid(4, 4, [255, 0, 0, 255])));
    input
        .pixels
        .insert("clip2".into(), (4, 4, solid(4, 4, [0, 255, 0, 128])));

    let mut base = raster_layer("base", 4, 4);
    let mut clip1 = raster_layer("clip1", 4, 4);
    clip1.clipping_mask = Some(true);
    clip1.blend_mode = BlendMode::Multiply;
    let mut clip2 = raster_layer("clip2", 4, 4);
    clip2.clipping_mask = Some(true);

    // Top-first stack order: [clip2, clip1, base].
    let doc = PtzDocumentContent {
        id: "d".into(),
        name: "d".into(),
        width: 4.0,
        height: 4.0,
        layers: vec![clip2.clone(), clip1.clone(), base.clone()],
        selection: None,
    };
    let full = composite_layers(&doc, &input).expect("full");
    // Left half has blended pixels; right half must stay completely transparent!
    assert!(full.pixels[3] > 0);
    assert_eq!(&full.pixels[2 * 4..3 * 4], &[0, 0, 0, 0]);

    // Region parity: tiling 2x2 sub-regions must match full composite bit-for-bit.
    for ry in [0, 2] {
        for rx in [0, 2] {
            let reg = composite_layers_in_region_with_font_data(
                &doc,
                &input,
                None,
                CompositeRegion {
                    x: rx,
                    y: ry,
                    width: 2,
                    height: 2,
                },
            )
            .expect("region");
            for y in 0..2 {
                for x in 0..2 {
                    let full_i = ((ry + y) * 4 + (rx + x)) as usize * 4;
                    let reg_i = (y * 2 + x) as usize * 4;
                    assert_eq!(
                        &reg.pixels[reg_i..reg_i + 4],
                        &full.pixels[full_i..full_i + 4]
                    );
                }
            }
        }
    }

    // Hidden base hides all clipped children.
    base.visible = false;
    let hidden_base = composite_layers(
        &PtzDocumentContent {
            layers: vec![clip2, clip1.clone(), base],
            ..doc.clone()
        },
        &input,
    )
    .expect("hidden base");
    assert!(hidden_base.pixels.iter().all(|&b| b == 0));

    // Orphan clipped layer at bottom of stack renders unclipped (no panic).
    clip1.blend_mode = BlendMode::Normal;
    let orphan = composite_layers(
        &PtzDocumentContent {
            layers: vec![clip1],
            ..doc
        },
        &input,
    )
    .expect("orphan");
    assert_eq!(&orphan.pixels[0..4], &[255, 0, 0, 255]);
}
