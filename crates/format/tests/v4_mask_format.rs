use photrez_document::content::{BlendMode, LayerMaskMeta, LayerType, PtzLayer, Transform2D};
use photrez_format::export::{decode_grayscale_png_into, encode_grayscale_png};
use photrez_format::file::{PtzDocument, ViewportState};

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

fn base_layer(id: &str) -> PtzLayer {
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
        transform: identity_transform(),
        width: 16.0,
        height: 16.0,
        shape_params: None,
        text_data: None,
        mask: None,
        clipping_mask: None,
    }
}

#[test]
fn writer_emits_v3_without_v4_features_and_v4_with_mask_or_clipping() {
    let plain = PtzDocument {
        id: "doc-plain".to_owned(),
        name: "Plain".to_owned(),
        width: 16.0,
        height: 16.0,
        layers: vec![base_layer("l1")],
        active_layer_id: None,
        selection: None,
        viewport: ViewportState::default(),
        dirty: false,
    };
    let plain_json = plain.to_json().expect("serialize v3");
    let parsed_plain: serde_json::Value = serde_json::from_str(&plain_json).expect("valid json");
    assert_eq!(parsed_plain["version"], 3);
    assert!(parsed_plain["layers"][0].get("mask").is_none());
    assert!(parsed_plain["layers"][0].get("clippingMask").is_none());

    let mut masked_layer = base_layer("l1");
    masked_layer.mask = Some(LayerMaskMeta {
        enabled: true,
        inverted: true,
        linked: false,
        default_value: 0,
        width: 16,
        height: 16,
        transform: identity_transform(),
    });
    let mut clipped_layer = base_layer("l2");
    clipped_layer.clipping_mask = Some(true);
    let v4 = PtzDocument {
        layers: vec![clipped_layer, masked_layer],
        ..plain
    };
    let v4_json = v4.to_json().expect("serialize v4");
    let parsed_v4: serde_json::Value = serde_json::from_str(&v4_json).expect("valid json");
    assert_eq!(parsed_v4["version"], 4);

    let reloaded = PtzDocument::from_json_checked(&v4_json).expect("parse v4");
    assert_eq!(reloaded.layers[0].clipping_mask, Some(true));
    assert_eq!(reloaded.layers[1].mask, v4.layers[1].mask);
}

#[test]
fn reader_accepts_v1_through_v4_and_rejects_v5() {
    let base = PtzDocument {
        id: "doc-ver".to_owned(),
        name: "Ver".to_owned(),
        width: 8.0,
        height: 8.0,
        layers: vec![base_layer("l1")],
        active_layer_id: None,
        selection: None,
        viewport: ViewportState::default(),
        dirty: false,
    };
    let json = base.to_json().expect("serialize");
    for version in 1..=4 {
        let mut value: serde_json::Value = serde_json::from_str(&json).expect("json");
        value["version"] = serde_json::json!(version);
        let parsed = PtzDocument::from_json_checked(&value.to_string()).expect("valid version");
        assert!(parsed.layers[0].mask.is_none());
        assert!(parsed.layers[0].clipping_mask.is_none());
    }
    let mut v5: serde_json::Value = serde_json::from_str(&json).expect("json");
    v5["version"] = serde_json::json!(5);
    assert!(PtzDocument::from_json_checked(&v5.to_string()).is_err());
}

#[test]
fn grayscale_png_round_trip_is_lossless() {
    let gray: Vec<u8> = (0u8..16).map(|v| v * 17).collect();
    let png = encode_grayscale_png(4, 4, &gray).expect("encode grayscale");
    let mut decoded = vec![0u8; 16];
    let meta = decode_grayscale_png_into(&png, &mut decoded).expect("decode grayscale");
    assert_eq!((meta.width(), meta.height()), (4, 4));
    assert_eq!(decoded, gray);
}
