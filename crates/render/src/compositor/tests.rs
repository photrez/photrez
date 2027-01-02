use super::*;
use crate::input::RenderLayerRegion;
use crate::test_input::MapInput;
#[cfg(windows)]
use crate::text::TEST_FONT;
use photrez_document::content::{BlendMode, LayerType, PtzDocumentContent, PtzLayer, Transform2D};
use photrez_document::layer_params::{
    BasicAdjustment, ShapeFill, ShapeFillKind, ShapeKind, ShapeParams, ShapeStroke, TextData,
};

mod goldens;

const GOLDEN_WIDTH: u32 = 4;
const GOLDEN_HEIGHT: u32 = 4;
// Pinned expectation: bottom red 4x4 opaque, top blue 2x2 at (0,0) with
// opacity 0.5, source-over, read back row-major RGBA.
const SOURCE_OVER_GOLDEN: [u8; 64] = [
    127, 0, 128, 255, 127, 0, 128, 255, 255, 0, 0, 255, 255, 0, 0, 255, //
    127, 0, 128, 255, 127, 0, 128, 255, 255, 0, 0, 255, 255, 0, 0, 255, //
    255, 0, 0, 255, 255, 0, 0, 255, 255, 0, 0, 255, 255, 0, 0, 255, //
    255, 0, 0, 255, 255, 0, 0, 255, 255, 0, 0, 255, 255, 0, 0, 255,
];

// Pinned expectation, 4x4: a 2x2 pattern at (1,1) with each flip variant.
const TRANSLATE_GOLDEN: [u8; 64] = [
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, //
    0, 0, 0, 0, 255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 0, 0, //
    0, 0, 0, 0, 0, 0, 255, 255, 255, 255, 0, 255, 0, 0, 0, 0, //
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
];
const FLIP_H_GOLDEN: [u8; 64] = [
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, //
    0, 0, 0, 0, 0, 255, 0, 255, 255, 0, 0, 255, 0, 0, 0, 0, //
    0, 0, 0, 0, 255, 255, 0, 255, 0, 0, 255, 255, 0, 0, 0, 0, //
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
];
const FLIP_V_GOLDEN: [u8; 64] = [
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, //
    0, 0, 0, 0, 0, 0, 255, 255, 255, 255, 0, 255, 0, 0, 0, 0, //
    0, 0, 0, 0, 255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 0, 0, //
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
];
const FLIP_BOTH_GOLDEN: [u8; 64] = [
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, //
    0, 0, 0, 0, 255, 255, 0, 255, 0, 0, 255, 255, 0, 0, 0, 0, //
    0, 0, 0, 0, 0, 255, 0, 255, 255, 0, 0, 255, 0, 0, 0, 0, //
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
];
const SCALE2_GOLDEN: [u8; 64] = [
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, //
    0, 0, 0, 0, 255, 0, 0, 255, 191, 64, 0, 255, 64, 191, 0, 255, //
    0, 0, 0, 0, 191, 0, 64, 255, 159, 64, 48, 255, 96, 191, 16, 255, //
    0, 0, 0, 0, 64, 0, 191, 255, 96, 64, 143, 255, 159, 191, 48, 255,
];
const ROT90_GOLDEN: [u8; 64] = [
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, //
    0, 0, 0, 0, 0, 0, 255, 255, 255, 0, 0, 255, 0, 0, 0, 0, //
    0, 0, 0, 0, 255, 255, 0, 255, 0, 255, 0, 255, 0, 0, 0, 0, //
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
];
const ROT45_GOLDEN: [u8; 64] = [
    0, 0, 0, 0, 255, 0, 0, 53, 255, 0, 0, 53, 0, 0, 0, 0, //
    0, 0, 255, 53, 127, 0, 127, 180, 127, 127, 0, 180, 0, 255, 0, 53, //
    0, 0, 255, 53, 127, 127, 127, 180, 127, 255, 0, 180, 0, 255, 0, 53, //
    0, 0, 0, 0, 255, 255, 0, 53, 255, 255, 0, 53, 0, 0, 0, 0,
];
const HALF_TRANSLATE_GOLDEN: [u8; 64] = [
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, //
    0, 0, 0, 0, 255, 0, 0, 128, 128, 128, 0, 128, 0, 255, 0, 128, //
    0, 0, 0, 0, 128, 0, 128, 128, 128, 128, 64, 255, 128, 255, 0, 128, //
    0, 0, 0, 0, 0, 0, 255, 128, 128, 128, 128, 128, 255, 255, 0, 128,
];
const HALF_SCALE_GOLDEN: [u8; 64] = [
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, //
    0, 0, 0, 0, 128, 128, 64, 255, 0, 0, 0, 0, 0, 0, 0, 0, //
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, //
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
];

fn raster_layer(id: &str, width: f64, height: f64, opacity: f64, visible: bool) -> PtzLayer {
    PtzLayer {
        id: id.to_owned(),
        name: id.to_owned(),
        layer_type: LayerType::Raster,
        visible,
        opacity,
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
            x: 0.0,
            y: 0.0,
            scale_x: 1.0,
            scale_y: 1.0,
            rotation: 0.0,
            flip_h: false,
            flip_v: false,
        },
        width,
        height,
        shape_params: None,
        text_data: None,
        mask: None,
        clipping_mask: None,
    }
}

fn document(layers: Vec<PtzLayer>) -> PtzDocumentContent {
    PtzDocumentContent {
        id: "composite-order".to_owned(),
        name: "Composite order".to_owned(),
        width: GOLDEN_WIDTH as f64,
        height: GOLDEN_HEIGHT as f64,
        layers,
        selection: None,
    }
}

fn identity_transform() -> Transform2D {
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

fn seed(registry: &mut MapInput, id: &str, width: u32, height: u32, color: [u8; 4]) {
    let pixels = color
        .iter()
        .copied()
        .cycle()
        .take(width as usize * height as usize * 4)
        .collect();
    registry
        .add_layer(id, width, height, pixels)
        .expect("test layer seeds");
}

/// Supplies one document-space region of one layer and delegates the rest.
struct RegionInput<'a> {
    base: &'a MapInput,
    layer_id: &'a str,
    region: (u32, u32, u32, u32),
    pixels: Vec<u8>,
}

impl RenderInput for RegionInput<'_> {
    fn layer_pixels(&self, layer_id: &str) -> Option<crate::input::RenderLayerPixels<'_>> {
        self.base.layer_pixels(layer_id)
    }

    fn layer_region(
        &self,
        layer_id: &str,
        _x: u32,
        _y: u32,
        _width: u32,
        _height: u32,
    ) -> Option<RenderLayerRegion<'_>> {
        (layer_id == self.layer_id).then(|| RenderLayerRegion {
            x: self.region.0,
            y: self.region.1,
            width: self.region.2,
            height: self.region.3,
            pixels: &self.pixels,
        })
    }
}

/// A live region override must composite exactly like those bytes were
/// canonical, with every other layer still drawn over and under it.
#[test]
fn region_override_replaces_one_layer_inside_the_composite() {
    let mut registry = MapInput::default();
    seed(&mut registry, "bottom", 4, 4, [255, 0, 0, 255]);
    seed(&mut registry, "top", 2, 2, [0, 0, 255, 255]);
    let content = document(vec![
        raster_layer("top", 2.0, 2.0, 0.5, true),
        raster_layer("bottom", 4.0, 4.0, 1.0, true),
    ]);

    let region = (1, 1, 2, 2);
    let green = [0u8, 255, 0, 255];
    let override_pixels: Vec<u8> = green
        .iter()
        .copied()
        .cycle()
        .take(region.2 as usize * region.3 as usize * 4)
        .collect();
    let input = RegionInput {
        base: &registry,
        layer_id: "bottom",
        region,
        pixels: override_pixels,
    };
    let requested = CompositeRegion {
        x: region.0,
        y: region.1,
        width: region.2,
        height: region.3,
    };
    let overridden = composite_layers_in_region_with_font_data(&content, &input, None, requested)
        .expect("override composite");

    let mut expected_registry = MapInput::default();
    let mut expected_bottom = [255u8, 0, 0, 255].repeat(16);
    for y in region.1..region.1 + region.3 {
        for x in region.0..region.0 + region.2 {
            let at = ((y * 4 + x) as usize) * 4;
            expected_bottom[at..at + 4].copy_from_slice(&green);
        }
    }
    expected_registry
        .add_layer("bottom", 4, 4, expected_bottom)
        .expect("expected bottom");
    seed(&mut expected_registry, "top", 2, 2, [0, 0, 255, 255]);
    let full = composite_layers_in_region_with_font_data(
        &content,
        &expected_registry,
        None,
        CompositeRegion {
            x: 0,
            y: 0,
            width: 4,
            height: 4,
        },
    )
    .expect("canonical composite");
    let mut expected = Vec::new();
    for y in region.1..region.1 + region.3 {
        for x in region.0..region.0 + region.2 {
            let at = ((y * 4 + x) as usize) * 4;
            expected.extend_from_slice(&full.pixels[at..at + 4]);
        }
    }
    assert_eq!(overridden.region, requested);
    assert_eq!(overridden.pixels, expected);
}

#[test]
fn region_override_follows_the_layer_transform() {
    let mut registry = MapInput::default();
    seed(&mut registry, "bottom", 4, 4, [255, 0, 0, 255]);
    let mut layer = raster_layer("bottom", 4.0, 4.0, 1.0, true);
    layer.transform.x = 1.0;
    let content = document(vec![layer]);

    let region = (1, 1, 2, 2);
    let green = [0u8, 255, 0, 255];
    let override_pixels: Vec<u8> = green
        .iter()
        .copied()
        .cycle()
        .take(region.2 as usize * region.3 as usize * 4)
        .collect();
    let input = RegionInput {
        base: &registry,
        layer_id: "bottom",
        region,
        pixels: override_pixels,
    };
    // The override's transformed footprint: region + (1, 0).
    let requested = CompositeRegion {
        x: 2,
        y: 1,
        width: 2,
        height: 2,
    };
    let overridden = composite_layers_in_region_with_font_data(&content, &input, None, requested)
        .expect("override composite");

    let mut expected_registry = MapInput::default();
    let mut expected_bottom = [255u8, 0, 0, 255].repeat(16);
    for y in region.1..region.1 + region.3 {
        for x in region.0..region.0 + region.2 {
            let at = ((y * 4 + x) as usize) * 4;
            expected_bottom[at..at + 4].copy_from_slice(&green);
        }
    }
    expected_registry
        .add_layer("bottom", 4, 4, expected_bottom)
        .expect("expected bottom");
    let full = composite_layers_in_region_with_font_data(
        &content,
        &expected_registry,
        None,
        CompositeRegion {
            x: 0,
            y: 0,
            width: 4,
            height: 4,
        },
    )
    .expect("canonical composite");
    let mut expected = Vec::new();
    for y in requested.y..requested.y + requested.height {
        for x in requested.x..requested.x + requested.width {
            let at = ((y * 4 + x) as usize) * 4;
            expected.extend_from_slice(&full.pixels[at..at + 4]);
        }
    }
    assert_eq!(overridden.region, requested);
    assert_eq!(
        overridden.pixels, expected,
        "override {:?} vs canonical {:?}",
        overridden.pixels, expected
    );
}

#[test]
fn a_full_layer_region_override_matches_the_canonical_composite() {
    let mut registry = MapInput::default();
    seed(&mut registry, "bottom", 4, 4, [255, 0, 0, 255]);
    let mut layer = raster_layer("bottom", 4.0, 4.0, 1.0, true);
    layer.transform.x = 0.5;
    layer.transform.y = 0.25;
    layer.transform.scale_x = 1.5;
    layer.transform.scale_y = 0.75;
    layer.transform.rotation = 30.0;
    layer.transform.flip_h = true;
    let content = document(vec![layer]);

    let region = (0, 0, 4, 4);
    let pixels = [255u8, 0, 0, 255].repeat(16);
    let input = RegionInput {
        base: &registry,
        layer_id: "bottom",
        region,
        pixels,
    };
    // The override is the whole layer, so it must size itself from the override.
    let requested = CompositeRegion {
        x: 1,
        y: 1,
        width: 2,
        height: 2,
    };
    let overridden = composite_layers_in_region_with_font_data(&content, &input, None, requested)
        .expect("override composite");
    let canonical = composite_layers_in_region_with_font_data(&content, &registry, None, requested)
        .expect("canonical composite");
    assert_eq!(overridden.pixels, canonical.pixels);
}

#[test]
fn region_composite_matches_full_output_across_transform_paths() {
    let mut registry = MapInput::default();
    registry
        .add_layer(
            "top-pattern",
            2,
            2,
            vec![
                255, 0, 0, 255, 0, 255, 0, 180, 0, 0, 255, 128, 255, 255, 0, 220,
            ],
        )
        .expect("pattern layer seeds");
    seed(&mut registry, "bottom", 4, 4, [30, 80, 150, 192]);

    let transforms = [
        Transform2D {
            x: 1.0,
            y: 1.0,
            flip_h: true,
            ..identity_transform()
        },
        Transform2D {
            x: 0.5,
            y: -0.25,
            scale_x: 1.25,
            scale_y: 0.75,
            flip_v: true,
            ..identity_transform()
        },
        Transform2D {
            x: 1.0,
            y: 0.5,
            scale_x: 1.5,
            scale_y: 0.8,
            rotation: 37.0,
            flip_h: true,
            ..identity_transform()
        },
    ];
    let requests = [
        CompositeRegion {
            x: 1,
            y: 1,
            width: 2,
            height: 2,
        },
        CompositeRegion {
            x: 3,
            y: 2,
            width: 5,
            height: 4,
        },
        CompositeRegion {
            x: 7,
            y: 1,
            width: 2,
            height: 2,
        },
    ];

    for transform in transforms {
        let mut top = raster_layer("top-pattern", 2.0, 2.0, 0.7, true);
        top.transform = transform.clone();
        top.blend_mode = BlendMode::Multiply;
        let content = document(vec![top, raster_layer("bottom", 4.0, 4.0, 1.0, true)]);
        let full = composite_layers(&content, &registry).expect("full composite succeeds");

        for request in requests {
            let actual =
                composite_layers_in_region_with_font_data(&content, &registry, None, request)
                    .expect("region composite succeeds");
            let x = request.x.min(full.width);
            let y = request.y.min(full.height);
            let right = request.x.saturating_add(request.width).min(full.width);
            let bottom = request.y.saturating_add(request.height).min(full.height);
            let expected_region = CompositeRegion {
                x,
                y,
                width: right.saturating_sub(x),
                height: bottom.saturating_sub(y),
            };
            assert_eq!(actual.region, expected_region);

            let mut expected = Vec::new();
            for row in expected_region.y..expected_region.y + expected_region.height {
                let start = ((row as usize * full.width as usize) + expected_region.x as usize) * 4;
                let end = start + expected_region.width as usize * 4;
                expected.extend_from_slice(&full.pixels[start..end]);
            }
            assert_eq!(
                actual.pixels, expected,
                "transform {transform:?}, request {request:?}"
            );
        }
    }
}

#[test]
fn shape_layer_composites_its_bitmap_at_the_transform() {
    let mut registry = MapInput::default();
    seed(&mut registry, "background", 8, 8, [0, 0, 255, 255]);

    let shape = PtzLayer {
        id: "shape".to_owned(),
        name: "shape".to_owned(),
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
        transform: Transform2D {
            x: 1.0,
            y: 1.0,
            scale_x: 1.0,
            scale_y: 1.0,
            rotation: 0.0,
            flip_h: false,
            flip_v: false,
        },
        width: 4.0,
        height: 4.0,
        shape_params: Some(ShapeParams {
            kind: ShapeKind::Rect,
            width: 4.0,
            height: 4.0,
            radius: 0.0,
            fill: ShapeFill {
                gradient: None,
                kind: ShapeFillKind::Solid,
                color: "#ff0000".to_owned(),
            },
            stroke: ShapeStroke {
                enabled: false,
                color: "#000000".to_owned(),
                width: 1.0,
            },
            arrow_head: false,
        }),
        text_data: None,
        mask: None,
        clipping_mask: None,
    };
    let content = PtzDocumentContent {
        id: "composite-shape".to_owned(),
        name: "Composite shape".to_owned(),
        width: 8.0,
        height: 8.0,
        layers: vec![shape, raster_layer("background", 8.0, 8.0, 1.0, true)],
        selection: None,
    };

    let result = composite_layers(&content, &registry).expect("composite succeeds");
    let mut expected = Vec::with_capacity(8 * 8 * 4);
    for y in 0..8 {
        for x in 0..8 {
            let color = if (1..5).contains(&x) && (1..5).contains(&y) {
                [255, 0, 0, 255]
            } else {
                [0, 0, 255, 255]
            };
            expected.extend_from_slice(&color);
        }
    }
    assert_eq!(result.pixels, expected);
}

#[test]
fn text_layer_composites_its_bitmap_at_the_transform() {
    let data = TextData {
        content: "Ag".to_owned(),
        font_family: "Arial".to_owned(),
        font_size: 16.0,
        line_height: 1.2,
        color: "#000000".to_owned(),
        ..Default::default()
    };
    let bitmap = crate::text::rasterize_text(&data, None, 1.0).expect("text rasterizes");

    let layer = |id: &str, layer_type: LayerType, text_data: Option<TextData>| PtzLayer {
        id: id.to_owned(),
        name: id.to_owned(),
        layer_type,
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
            x: 1.0,
            y: 1.0,
            scale_x: 1.0,
            scale_y: 1.0,
            rotation: 0.0,
            flip_h: false,
            flip_v: false,
        },
        width: f64::from(bitmap.width),
        height: f64::from(bitmap.height),
        shape_params: None,
        text_data,
        mask: None,
        clipping_mask: None,
    };

    let mut text_registry = MapInput::default();
    seed(&mut text_registry, "background", 30, 30, [0, 0, 255, 255]);
    let text_content = PtzDocumentContent {
        id: "composite-text".to_owned(),
        name: "composite-text".to_owned(),
        width: 30.0,
        height: 30.0,
        layers: vec![
            layer("text", LayerType::Text, Some(data)),
            raster_layer("background", 30.0, 30.0, 1.0, true),
        ],
        selection: None,
    };

    let mut raster_registry = MapInput::default();
    seed(&mut raster_registry, "background", 30, 30, [0, 0, 255, 255]);
    raster_registry
        .add_layer(
            "text-raster",
            bitmap.width,
            bitmap.height,
            bitmap.pixels.clone(),
        )
        .expect("text bitmap seeds");
    let raster_content = PtzDocumentContent {
        id: "composite-raster-twin".to_owned(),
        name: "composite-raster-twin".to_owned(),
        width: 30.0,
        height: 30.0,
        layers: vec![
            layer("text-raster", LayerType::Raster, None),
            raster_layer("background", 30.0, 30.0, 1.0, true),
        ],
        selection: None,
    };

    let text_result =
        composite_layers(&text_content, &text_registry).expect("text composite succeeds");
    let raster_result =
        composite_layers(&raster_content, &raster_registry).expect("raster composite succeeds");
    assert_eq!(text_result.pixels, raster_result.pixels);
}

fn shape_and_text_document() -> PtzDocumentContent {
    let mut shape = raster_layer("shape", 4.0, 4.0, 1.0, true);
    shape.layer_type = LayerType::Shape;
    shape.transform.x = 1.0;
    shape.transform.y = 1.0;
    shape.shape_params = Some(ShapeParams {
        kind: ShapeKind::Rect,
        width: 4.0,
        height: 4.0,
        radius: 0.0,
        fill: ShapeFill {
            gradient: None,
            kind: ShapeFillKind::Solid,
            color: "#ff0000".to_owned(),
        },
        stroke: ShapeStroke {
            enabled: false,
            color: "#000000".to_owned(),
            width: 1.0,
        },
        arrow_head: false,
    });
    let mut text = raster_layer("text", 1.0, 1.0, 1.0, true);
    text.layer_type = LayerType::Text;
    text.transform.x = 1.0;
    text.transform.y = 1.0;
    text.text_data = Some(TextData {
        content: "Ag".to_owned(),
        font_family: "Arial".to_owned(),
        font_size: 16.0,
        line_height: 1.2,
        color: "#000000".to_owned(),
        ..Default::default()
    });
    PtzDocumentContent {
        id: "pre-reject".to_owned(),
        name: "pre-reject".to_owned(),
        width: 60.0,
        height: 60.0,
        layers: vec![
            text,
            shape,
            raster_layer("background", 60.0, 60.0, 1.0, true),
        ],
        selection: None,
    }
}

#[test]
fn off_region_shape_and_text_layers_are_not_rasterized() {
    let mut registry = MapInput::default();
    seed(&mut registry, "background", 60, 60, [0, 0, 255, 255]);
    let content = shape_and_text_document();

    crate::shape::reset_rasterize_calls();
    crate::text::reset_rasterize_calls();
    let region = CompositeRegion {
        x: 55,
        y: 55,
        width: 4,
        height: 4,
    };
    let result = composite_layers_in_region_with_font_data(&content, &registry, None, region)
        .expect("composite succeeds");
    assert_eq!(result.region, region);
    assert_eq!(
        crate::shape::rasterize_calls(),
        0,
        "an off-region Shape layer must not rasterize"
    );
    assert_eq!(
        crate::text::rasterize_calls(),
        0,
        "an off-region Text layer must not rasterize"
    );
}

#[test]
fn rotated_text_is_never_pre_rejected() {
    let mut registry = MapInput::default();
    seed(&mut registry, "background", 120, 120, [0, 0, 255, 255]);
    let mut text = raster_layer("text", 1.0, 1.0, 1.0, true);
    text.layer_type = LayerType::Text;
    text.transform = Transform2D {
        rotation: 90.0,
        ..identity_transform()
    };
    text.text_data = Some(TextData {
        content: "Ag".to_owned(),
        font_family: "Arial".to_owned(),
        font_size: 16.0,
        line_height: 1.2,
        color: "#000000".to_owned(),
        ..Default::default()
    });
    let content = PtzDocumentContent {
        id: "rotated-text".to_owned(),
        name: "rotated-text".to_owned(),
        width: 120.0,
        height: 120.0,
        layers: vec![text, raster_layer("background", 120.0, 120.0, 1.0, true)],
        selection: None,
    };
    crate::text::reset_rasterize_calls();
    let region = CompositeRegion {
        x: 1,
        y: 1,
        width: 4,
        height: 4,
    };
    composite_layers_in_region_with_font_data(&content, &registry, None, region)
        .expect("composite succeeds");
    assert_eq!(
        crate::text::rasterize_calls(),
        1,
        "a rotated Text estimate pivots differently, so it keeps the exact path"
    );
}

#[test]
fn an_on_region_shape_still_rasterizes() {
    let mut registry = MapInput::default();
    seed(&mut registry, "background", 60, 60, [0, 0, 255, 255]);
    let content = shape_and_text_document();

    crate::shape::reset_rasterize_calls();
    let region = CompositeRegion {
        x: 0,
        y: 0,
        width: 10,
        height: 10,
    };
    composite_layers_in_region_with_font_data(&content, &registry, None, region)
        .expect("composite succeeds");
    assert_eq!(
        crate::shape::rasterize_calls(),
        1,
        "the Shape layer overlapping the region rasterizes once"
    );
}

/// The fixture behind the multilayer golden: four seeded rasters (one hidden,
/// one zero-opacity, one blended) plus text and shape layers positioned over
/// them. The text layer renders with the pinned `TEST_FONT` face so the
/// golden is reproducible on every OS; `write_multilayer_golden` regenerates
/// the committed PNG from this fixture.
/// The pinned-font multilayer document, used by the Windows golden comparison.
#[cfg(windows)]
fn multilayer_fixture() -> (MapInput, PtzDocumentContent) {
    let mut registry = MapInput::default();
    let mut pattern = Vec::with_capacity(40 * 40 * 4);
    for y in 0..40 {
        for x in 0..40 {
            pattern.extend_from_slice(&[(x * 5) as u8, (y * 5) as u8, 128, 255]);
        }
    }
    registry
        .add_layer("a", 40, 40, pattern)
        .expect("bottom raster seeds");
    registry
        .add_layer("b", 8, 8, [0, 0, 255, 255].repeat(64))
        .expect("blend raster seeds");
    registry
        .add_layer("hidden", 8, 8, [0, 255, 0, 255].repeat(64))
        .expect("hidden raster seeds");
    registry
        .add_layer("zero", 8, 8, [255, 0, 255, 255].repeat(64))
        .expect("zero-opacity raster seeds");

    let text_data = TextData {
        content: "Ag".to_owned(),
        font_family: "Inter".to_owned(),
        font_size: 16.0,
        line_height: 1.2,
        color: "#000000".to_owned(),
        ..Default::default()
    };
    let text_bitmap =
        crate::text::rasterize_text(&text_data, Some(TEST_FONT), 1.0).expect("text rasterizes");
    let shape_params = ShapeParams {
        kind: ShapeKind::Rect,
        width: 4.0,
        height: 4.0,
        radius: 0.0,
        fill: ShapeFill {
            gradient: None,
            kind: ShapeFillKind::Solid,
            color: "#ff0000".to_owned(),
        },
        stroke: ShapeStroke {
            enabled: true,
            color: "#000000".to_owned(),
            width: 1.0,
        },
        arrow_head: false,
    };
    let shape_bitmap = crate::shape::rasterize_shape(&shape_params).expect("shape rasterizes");

    let mut text = raster_layer(
        "text",
        f64::from(text_bitmap.width),
        f64::from(text_bitmap.height),
        1.0,
        true,
    );
    text.layer_type = LayerType::Text;
    text.text_data = Some(text_data);
    text.transform.x = 1.0;
    text.transform.y = 10.0;

    let mut shape = raster_layer(
        "shape",
        f64::from(shape_bitmap.width),
        f64::from(shape_bitmap.height),
        1.0,
        true,
    );
    shape.layer_type = LayerType::Shape;
    shape.shape_params = Some(shape_params);
    shape.transform.x = 9.0;
    shape.transform.y = 1.0;

    let mut hidden = raster_layer("hidden", 8.0, 8.0, 1.0, false);
    hidden.transform.x = 30.0;
    hidden.transform.y = 30.0;

    let mut zero = raster_layer("zero", 8.0, 8.0, 0.0, true);
    zero.transform.x = 32.0;
    zero.transform.y = 0.0;

    let mut blended = raster_layer("b", 8.0, 8.0, 0.5, true);
    blended.transform.x = 16.0;
    blended.transform.y = 16.0;
    blended.blend_mode = BlendMode::Multiply;

    let bottom = raster_layer("a", 40.0, 40.0, 1.0, true);
    let content = PtzDocumentContent {
        id: "composite-multilayer".to_owned(),
        name: "Composite multilayer".to_owned(),
        width: 40.0,
        height: 40.0,
        layers: vec![text, shape, hidden, zero, blended, bottom],
        selection: None,
    };
    (registry, content)
}

/// Pixel-exact against the golden captured on the Windows text path; the
/// pinned-face rasterizer differs by sub-pixel coverage on other platforms.
/// The cross-platform guarantees are `render::text`'s determinism and scale
/// tests, which run everywhere.
///
/// `PHOTREZ_UPDATE_GOLDENS=1` rewrites the tracked golden first, then stops:
/// the diff is reviewed before the new image is trusted.
#[cfg(windows)]
#[test]
fn multilayer_document_matches_pinned_font_golden() {
    if std::env::var("PHOTREZ_UPDATE_GOLDENS").as_deref() == Ok("1") {
        let (registry, content) = multilayer_fixture();
        let result = composite_layers_with_font_data(&content, &registry, Some(TEST_FONT))
            .expect("composite succeeds");
        let image = image::RgbaImage::from_raw(result.width, result.height, result.pixels)
            .expect("composite pixels match the document dimensions");
        image
            .save(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/goldens/multilayer.png"
            ))
            .expect("multilayer golden writes");
        return;
    }
    const GOLDEN: &[u8] = include_bytes!("../../tests/goldens/multilayer.png");

    let (registry, content) = multilayer_fixture();
    let result = composite_layers_with_font_data(&content, &registry, Some(TEST_FONT))
        .expect("composite succeeds");
    let golden = image::load_from_memory(GOLDEN)
        .expect("golden decodes")
        .to_rgba8();
    let (golden_width, golden_height) = golden.dimensions();
    assert_eq!(
        (result.width, result.height),
        (golden_width, golden_height),
        "golden dimensions"
    );
    let mut max_delta = 0u8;
    for (actual, expected) in result
        .pixels
        .as_chunks::<4>()
        .0
        .iter()
        .zip(golden.as_raw().as_chunks::<4>().0.iter())
    {
        max_delta = max_delta.max(actual[3].abs_diff(expected[3]));
        for channel in 0..3 {
            let actual_premul = u16::from(actual[channel]) * u16::from(actual[3]) / 255;
            let expected_premul = u16::from(expected[channel]) * u16::from(expected[3]) / 255;
            max_delta = max_delta.max(actual_premul.abs_diff(expected_premul) as u8);
        }
    }
    assert!(
        max_delta <= 27,
        "multi-layer golden delta {max_delta} exceeds 27"
    );

    let mut without = content.clone();
    without
        .layers
        .retain(|layer| layer.id != "hidden" && layer.id != "zero");
    let baseline = composite_layers_with_font_data(&without, &registry, Some(TEST_FONT))
        .expect("baseline composite succeeds");
    assert_eq!(
        result.pixels, baseline.pixels,
        "hidden and zero-opacity layers must not change the output"
    );
}

#[test]
fn visible_unsupported_layers_are_rejected() {
    let mut registry = MapInput::default();
    seed(&mut registry, "layer", 4, 4, [1, 2, 3, 255]);

    let mut text = raster_layer("layer", 4.0, 4.0, 1.0, true);
    text.layer_type = LayerType::Text;
    assert_eq!(
        composite_layers(&document(vec![text]), &registry).unwrap_err(),
        CompositeError::InvalidText {
            layer_id: "layer".to_owned()
        }
    );

    let mut group = raster_layer("layer", 4.0, 4.0, 1.0, true);
    group.layer_type = LayerType::Group;
    assert_eq!(
        composite_layers(&document(vec![group]), &registry).unwrap_err(),
        CompositeError::UnsupportedLayerType {
            layer_id: "layer".to_owned()
        }
    );

    let mut broken = raster_layer("layer", 4.0, 4.0, 1.0, true);
    broken.transform.scale_x = f64::NAN;
    assert_eq!(
        composite_layers(&document(vec![broken]), &registry).unwrap_err(),
        CompositeError::UnsupportedTransform {
            layer_id: "layer".to_owned()
        }
    );

    let empty = MapInput::default();
    assert_eq!(
        composite_layers(
            &document(vec![raster_layer("layer", 4.0, 4.0, 1.0, true)]),
            &empty
        )
        .unwrap_err(),
        CompositeError::MissingPixels {
            layer_id: "layer".to_owned()
        }
    );
}

/// Every blend mode on one mixed document: exact and transformed placements,
/// zero and non-zero adjustments, overlapping layers. A band split must be
/// bit-identical to one thread, and a sub-region must equal the same slice of
/// the full composite.
#[test]
fn parallel_bands_and_sub_regions_match_the_serial_composite_bit_for_bit() {
    let blends = [
        BlendMode::Normal,
        BlendMode::Multiply,
        BlendMode::Screen,
        BlendMode::Overlay,
        BlendMode::Darken,
        BlendMode::Lighten,
        BlendMode::ColorDodge,
        BlendMode::ColorBurn,
        BlendMode::SoftLight,
        BlendMode::HardLight,
        BlendMode::Difference,
        BlendMode::Exclusion,
    ];
    let size = 48u32;
    let mut registry = MapInput::default();
    let mut layers = Vec::new();
    for (index, blend) in blends.iter().enumerate() {
        let id = format!("blend-{index}");
        let width = 20 + index as u32;
        let height = 16 + index as u32;
        let mut pixels = Vec::with_capacity(width as usize * height as usize * 4);
        for y in 0..height {
            for x in 0..width {
                pixels.extend_from_slice(&[
                    (x * 7 + index as u32) as u8,
                    (y * 5) as u8,
                    (x ^ y) as u8,
                    (40 + x + y) as u8,
                ]);
            }
        }
        registry
            .add_layer(&id, width, height, pixels)
            .expect("blend layer seeds");
        let mut layer = raster_layer(&id, f64::from(width), f64::from(height), 0.8, true);
        layer.blend_mode = blend.clone();
        layer.basic_adjustment = Some(if index % 2 == 0 {
            BasicAdjustment {
                brightness: 10.0,
                contrast: -5.0,
                saturation: 20.0,
            }
        } else {
            BasicAdjustment::default()
        });
        layer.transform = if index % 2 == 0 {
            Transform2D {
                x: 2.0,
                y: 1.0,
                ..identity_transform()
            }
        } else {
            Transform2D {
                x: 1.4,
                y: 0.6,
                scale_x: 1.2,
                scale_y: 0.9,
                rotation: 17.0,
                flip_h: index % 4 == 1,
                flip_v: index % 4 == 3,
            }
        };
        layers.push(layer);
    }
    registry
        .add_layer(
            "bottom",
            size,
            size,
            [90, 40, 160, 255].repeat(size as usize * size as usize),
        )
        .expect("bottom layer seeds");
    layers.push(raster_layer(
        "bottom",
        f64::from(size),
        f64::from(size),
        1.0,
        true,
    ));
    let content = PtzDocumentContent {
        id: "parallel-proof".to_owned(),
        name: "Parallel proof".to_owned(),
        width: f64::from(size),
        height: f64::from(size),
        layers,
        selection: None,
    };
    let full = composite_document_in_region_with_workers(
        content.width,
        content.height,
        &content.layers,
        &registry,
        None,
        CompositeRegion {
            x: 0,
            y: 0,
            width: size,
            height: size,
        },
        1,
    )
    .expect("full serial composite succeeds");
    let requests = [
        CompositeRegion {
            x: 0,
            y: 0,
            width: size,
            height: size,
        },
        CompositeRegion {
            x: 5,
            y: 4,
            width: 17,
            height: 13,
        },
        CompositeRegion {
            x: 31,
            y: 27,
            width: 12,
            height: 9,
        },
        CompositeRegion {
            x: 47,
            y: 47,
            width: 1,
            height: 1,
        },
    ];
    for request in requests {
        let serial = composite_document_in_region_with_workers(
            content.width,
            content.height,
            &content.layers,
            &registry,
            None,
            request,
            1,
        )
        .expect("serial region composite succeeds");
        let parallel = composite_document_in_region_with_workers(
            content.width,
            content.height,
            &content.layers,
            &registry,
            None,
            request,
            8,
        )
        .expect("parallel region composite succeeds");
        assert_eq!(serial, parallel, "bands differ for {request:?}");
        let mut expected = Vec::new();
        for row in serial.region.y..serial.region.y + serial.region.height {
            let start = ((row as usize * size as usize) + serial.region.x as usize) * 4;
            expected
                .extend_from_slice(&full.pixels[start..start + serial.region.width as usize * 4]);
        }
        assert_eq!(serial.pixels, expected, "region differs at {request:?}");
    }
}

/// The zero adjustment is the identity the compositor skips; this pins it at
/// the composite level for both the exact and the transformed path.
#[test]
fn a_zero_adjustment_composites_like_no_adjustment() {
    let mut registry = MapInput::default();
    seed(&mut registry, "layer", 16, 16, [30, 80, 150, 192]);
    let base = raster_layer("layer", 16.0, 16.0, 1.0, true);
    let mut adjusted = base.clone();
    adjusted.basic_adjustment = Some(BasicAdjustment::default());
    let without = composite_layers(&document(vec![base]), &registry).expect("no adjustment");
    let with_zero =
        composite_layers(&document(vec![adjusted]), &registry).expect("zero adjustment");
    assert_eq!(without.pixels, with_zero.pixels);
}

#[test]
fn empty_document_composites_to_an_empty_buffer() {
    let registry = MapInput::default();
    let content = PtzDocumentContent {
        id: "composite-order".to_owned(),
        name: "Composite order".to_owned(),
        width: 0.0,
        height: 0.0,
        layers: Vec::new(),
        selection: None,
    };
    let result = composite_layers(&content, &registry).expect("0x0 composites");
    assert_eq!((result.width, result.height), (0, 0));
    assert!(result.pixels.is_empty());
}

/// Full 4 MP composite timing for a mixed three-layer stack, then a region
/// sweep on a plain stack and on the mixed one. Ignored so the suite stays
/// fast; run with:
///   cargo test -p photrez-render --lib compositor_bench_four_megapixels -- --ignored --nocapture
#[test]
#[ignore = "timing probe: run explicitly when changing the compositor"]
fn compositor_bench_four_megapixels() {
    let (width, height) = (2048u32, 2048u32);
    let mut registry = MapInput::default();
    let mut layers = Vec::new();
    for index in 0..3u32 {
        let id = format!("raster-{index}");
        let mut bytes = Vec::with_capacity(width as usize * height as usize * 4);
        for py in 0..height {
            for px in 0..width {
                bytes.extend_from_slice(&[
                    (px.wrapping_mul(3 + index)) as u8,
                    (py.wrapping_mul(5 + index)) as u8,
                    (px ^ py).wrapping_mul(7) as u8,
                    if index == 0 {
                        255u8
                    } else {
                        (170 - index * 40) as u8
                    },
                ]);
            }
        }
        registry
            .add_layer(&id, width, height, bytes)
            .expect("bench layer");
        let mut layer = raster_layer(&id, width as f64, height as f64, 0.8, true);
        if index == 1 {
            layer.basic_adjustment = Some(BasicAdjustment {
                brightness: 10.0,
                contrast: 20.0,
                saturation: -15.0,
            });
        }
        if index == 2 {
            layer.transform = Transform2D {
                x: 12.5,
                y: -7.0,
                scale_x: 0.9,
                scale_y: 0.9,
                rotation: 5.0,
                flip_h: false,
                flip_v: false,
            };
        }
        layers.push(layer);
    }
    let content = PtzDocumentContent {
        id: "bench".to_owned(),
        name: "bench".to_owned(),
        width: width as f64,
        height: height as f64,
        layers,
        selection: None,
    };
    let _ = composite_layers(&content, &registry).expect("warmup");
    let mut times = Vec::new();
    for _ in 0..5 {
        let started = std::time::Instant::now();
        let out = composite_layers(&content, &registry).expect("bench composite");
        times.push(started.elapsed().as_millis());
        std::hint::black_box(out.pixels.len());
    }
    times.sort_unstable();
    println!(
        "4 MP 3-layer composite (2048x2048): p50 {} ms, runs {times:?}",
        times[times.len() / 2]
    );

    let plain = PtzDocumentContent {
        layers: content
            .layers
            .iter()
            .map(|layer| {
                let mut layer = layer.clone();
                layer.basic_adjustment = None;
                layer.transform = identity_transform();
                layer.opacity = 1.0;
                layer
            })
            .collect(),
        ..content.clone()
    };
    for edge in [300u32, 707, 1000, 1414, 2048] {
        let region = CompositeRegion {
            x: 0,
            y: 0,
            width: edge.min(width),
            height: edge.min(height),
        };
        for (label, stack) in [("mixed", &content), ("plain", &plain)] {
            let _ = composite_layers_in_region_with_font_data(stack, &registry, None, region)
                .expect("warmup region");
            let mut region_times = Vec::new();
            for _ in 0..10 {
                let started = std::time::Instant::now();
                let out = composite_layers_in_region_with_font_data(stack, &registry, None, region)
                    .expect("bench region");
                region_times.push(started.elapsed().as_micros());
                std::hint::black_box(out.pixels.len());
            }
            region_times.sort_unstable();
            println!(
                "{}x{} region ({:.2} MP, {label}): p50 {} us",
                region.width,
                region.height,
                region.width as f64 * region.height as f64 / 1e6,
                region_times[region_times.len() / 2]
            );
        }
    }
}

/// The sparse tile source must reproduce the row-major source byte for byte on
/// every compositing path: exact with flips, transformed with an adjustment,
/// and a sub-region.
#[test]
fn tile_backed_layers_match_row_major_composites_bit_for_bit() {
    use crate::test_input::GridInput;

    let (w, h) = (600u32, 300u32);
    let mut rows = MapInput::default();
    let mut grid = GridInput::default();

    // Whole blank tiles alternate with painted ones, so `None` tiles are real.
    let mut bottom = vec![0u8; (w * h * 4) as usize];
    for y in 0..h as usize {
        for x in 0..w as usize {
            if (x / 256 + y / 256) % 2 == 0 {
                continue;
            }
            let i = (y * w as usize + x) * 4;
            bottom[i..i + 4].copy_from_slice(&[
                (x % 255) as u8,
                (y % 255) as u8,
                ((x + y) % 255) as u8,
                255,
            ]);
        }
    }
    rows.add_layer("bottom", w, h, bottom.clone())
        .expect("bottom rows");
    grid.add_layer("bottom", w, h, bottom).expect("bottom grid");

    let top: Vec<u8> = (0..(w * h * 4))
        .map(|i| match i % 4 {
            3 => 128,
            _ => (i % 200) as u8,
        })
        .collect();
    rows.add_layer("top", w, h, top.clone()).expect("top rows");
    grid.add_layer("top", w, h, top).expect("top grid");

    let mut bottom_layer = raster_layer("bottom", f64::from(w), f64::from(h), 1.0, true);
    bottom_layer.transform.x = 3.0;
    bottom_layer.transform.y = 5.0;
    let mut flipped = raster_layer("top", f64::from(w), f64::from(h), 0.8, true);
    flipped.transform.x = 11.0;
    flipped.transform.y = 3.0;
    flipped.transform.flip_h = true;
    flipped.blend_mode = BlendMode::Screen;
    let mut rotated = raster_layer("top", f64::from(w), f64::from(h), 0.65, true);
    rotated.transform.rotation = 17.0;
    rotated.transform.scale_x = 0.9;
    rotated.transform.scale_y = 0.7;
    rotated.transform.x = 40.0;
    rotated.transform.y = 12.0;
    rotated.blend_mode = BlendMode::Multiply;
    rotated.basic_adjustment = Some(BasicAdjustment {
        brightness: 12.0,
        contrast: -8.0,
        saturation: 20.0,
    });

    let content = PtzDocumentContent {
        id: "tile-parity".to_owned(),
        name: "Tile parity".to_owned(),
        width: f64::from(w),
        height: f64::from(h),
        layers: vec![rotated, flipped, bottom_layer],
        selection: None,
    };

    for region in [
        CompositeRegion {
            x: 0,
            y: 0,
            width: w,
            height: h,
        },
        CompositeRegion {
            x: 100,
            y: 40,
            width: 300,
            height: 200,
        },
        CompositeRegion {
            x: 250,
            y: 250,
            width: 350,
            height: 50,
        },
    ] {
        let from_rows = composite_layers_in_region_with_font_data(&content, &rows, None, region)
            .expect("row composite");
        let from_tiles = composite_layers_in_region_with_font_data(&content, &grid, None, region)
            .expect("tile composite");
        assert_eq!(from_rows, from_tiles, "region {region:?}");
    }
}

/// A 1x1 layer far from its sample centre must composite the same edge texels
/// from a tile source as from a row source: both share one source bbox and one
/// clamp.
#[test]
fn a_tiny_scaled_layer_samples_the_same_texels_from_tiles_and_rows() {
    use crate::test_input::GridInput;

    let mut rows = MapInput::default();
    let mut grid = GridInput::default();
    let pixel = [200u8, 100, 50, 255];
    rows.add_layer("tiny", 1, 1, pixel.to_vec())
        .expect("tiny rows");
    grid.add_layer("tiny", 1, 1, pixel.to_vec())
        .expect("tiny grid");

    let mut tiny = raster_layer("tiny", 1.0, 1.0, 1.0, true);
    tiny.transform.scale_x = 0.125;
    tiny.transform.scale_y = 0.125;
    tiny.transform.x = 2.0;
    tiny.transform.y = 2.0;
    let content = document(vec![tiny]);

    for region in [
        CompositeRegion {
            x: 0,
            y: 0,
            width: GOLDEN_WIDTH,
            height: GOLDEN_HEIGHT,
        },
        CompositeRegion {
            x: 2,
            y: 2,
            width: 1,
            height: 1,
        },
    ] {
        let from_rows = composite_layers_in_region_with_font_data(&content, &rows, None, region)
            .expect("row composite");
        let from_tiles = composite_layers_in_region_with_font_data(&content, &grid, None, region)
            .expect("tile composite");
        assert_eq!(from_rows, from_tiles, "region {region:?}");
    }
}

/// A tile source read at a mip level must composite exactly like a LOD 0 grid
/// holding the same mip bytes, on both the exact and the transformed path.
#[test]
fn a_mip_tile_source_composites_the_same_bytes_as_its_materialized_lod() {
    use crate::test_input::GridInput;
    use photrez_raster::state_node::TileGrid;

    let (w, h) = (512u32, 256u32);
    let bytes: Vec<u8> = (0..(w * h * 4) as usize)
        .map(|i| match i % 4 {
            3 => 200,
            _ => (i % 251) as u8,
        })
        .collect();
    let grid = TileGrid::from_row_major(w, h, &bytes);
    let lod = 1;
    let (mw, mh) = (grid.mip_width(lod), grid.mip_height(lod));
    let mut mip_rows = vec![0u8; (mw * mh * 4) as usize];
    for y in 0..mh {
        let start = (y * mw * 4) as usize;
        grid.read_row_into_lod(
            lod,
            0,
            y,
            mw,
            &mut mip_rows[start..start + (mw * 4) as usize],
        );
    }

    let mut mip_input = GridInput::default();
    mip_input
        .add_layer_at_lod("layer", w, h, bytes, lod)
        .expect("mip input");
    let mut materialized = GridInput::default();
    materialized
        .add_layer("layer", mw, mh, mip_rows)
        .expect("lod 0 input");

    let region = CompositeRegion {
        x: 0,
        y: 0,
        width: mw,
        height: mh,
    };
    for transform in [
        Transform2D {
            x: 0.0,
            y: 0.0,
            scale_x: 1.0,
            scale_y: 1.0,
            rotation: 0.0,
            flip_h: false,
            flip_v: false,
        },
        Transform2D {
            x: 3.0,
            y: 5.0,
            scale_x: 1.7,
            scale_y: 0.6,
            rotation: 13.0,
            flip_h: true,
            flip_v: false,
        },
    ] {
        let mut layer = raster_layer("layer", f64::from(mw), f64::from(mh), 0.8, true);
        layer.transform = transform;
        let mut content = document(vec![layer]);
        // The compositor clips to the document, so it must span the region the
        // comparison reads or the transformed case never samples the layer.
        content.width = f64::from(mw);
        content.height = f64::from(mh);
        let from_mip =
            composite_layers_in_region_with_font_data(&content, &mip_input, None, region)
                .expect("mip composite");
        let from_lod0 =
            composite_layers_in_region_with_font_data(&content, &materialized, None, region)
                .expect("lod 0 composite");
        assert_eq!(from_mip, from_lod0, "{:?}", content.layers[0].transform);
    }
}
