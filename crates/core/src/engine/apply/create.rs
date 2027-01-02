use super::*;
use crate::document::content::{BlendMode, LayerType, Transform2D};

impl DocumentCore {
    pub(super) fn apply_create_or_delete_arm(
        &mut self,
        command: Command,
    ) -> Result<(), ProtocolError> {
        match command {
            Command::AddLayer {
                id,
                name,
                width,
                height,
                index,
                x,
                y,
                layer_type,
                shape_params,
                text_data,
            } => {
                // Host owns identity and placement: the minted id and insertion
                // index travel with the command. Reject a duplicate or empty id.
                if self.layers.0.len() >= crate::limits::MAX_LAYER_COUNT {
                    return Err(ProtocolError {
                        code: "E_RESOURCE_LIMIT".to_string(),
                        message: format!(
                            "layer count limit ({}) exceeded",
                            crate::limits::MAX_LAYER_COUNT
                        ),
                    });
                }
                if id.is_empty() {
                    return Err(ProtocolError {
                        code: "E_INVALID".to_string(),
                        message: "a new layer needs a non-empty id".to_string(),
                    });
                }
                if self.layers.position_by_id(&id).is_some() {
                    return Err(ProtocolError {
                        code: "E_INVALID".to_string(),
                        message: format!("new layer id already present: {}", id),
                    });
                }
                let layer_x = x.unwrap_or(0.0);
                let layer_y = y.unwrap_or(0.0);
                if !layer_x.is_finite() || !layer_y.is_finite() {
                    return Err(ProtocolError {
                        code: "E_INVALID".to_string(),
                        message: "addLayer origin must be finite".to_string(),
                    });
                }
                if !width.is_finite() || !height.is_finite() || width < 0.0 || height < 0.0 {
                    return Err(ProtocolError {
                        code: "E_INVALID".to_string(),
                        message: "addLayer dimensions must be finite and non-negative".to_string(),
                    });
                }
                // A typed layer without its payload would save a document the
                // loader refuses on reopen.
                if matches!(layer_type.as_ref(), Some(LayerType::Shape)) && shape_params.is_none() {
                    return Err(ProtocolError {
                        code: "E_INVALID".to_string(),
                        message: "addLayer shape needs shape params".to_string(),
                    });
                }
                if matches!(layer_type.as_ref(), Some(LayerType::Text)) {
                    let Some(data) = &text_data else {
                        return Err(ProtocolError {
                            code: "E_INVALID".to_string(),
                            message: "addLayer text needs text data".to_string(),
                        });
                    };
                    if !data.content.is_empty() {
                        let font_px = data.font_size as f32;
                        if !data.font_size.is_finite()
                            || !font_px.is_finite()
                            || font_px <= 0.0
                            || font_px > crate::render::MAX_GLYPH_FONT_PX
                        {
                            return Err(ProtocolError {
                                code: "E_INVALID".to_string(),
                                message:
                                    "addLayer text font_size must be finite and within glyph limit"
                                        .to_string(),
                            });
                        }
                    }
                }
                let rid = {
                    let used: HashSet<ResourceId> =
                        self.layers.iter().filter_map(|l| l.resource_id).collect();
                    self.mint_resource(&used)
                };
                let _e = self.begin_forward("Add Layer");
                let kind = layer_type.unwrap_or(LayerType::Raster);
                let layer = PtzLayer {
                    id: id.clone(),
                    name,
                    layer_type: kind.clone(),
                    visible: true,
                    opacity: 1.0,
                    locked: false,
                    is_background: None,
                    lock_transparency: None,
                    lock_position: None,
                    lock_rotation: None,
                    has_adjustments: Some(false),
                    basic_adjustment: None,
                    resource_id: Some(rid),
                    blend_mode: BlendMode::Normal,
                    transform: Transform2D {
                        x: layer_x,
                        y: layer_y,
                        scale_x: 1.0,
                        scale_y: 1.0,
                        rotation: 0.0,
                        flip_h: false,
                        flip_v: false,
                    },
                    width,
                    height,
                    // Typed add is metadata only: carry the matching nested
                    // payload verbatim (rasterization stays host-side).
                    shape_params: match kind {
                        LayerType::Shape => shape_params,
                        _ => None,
                    },
                    text_data: match kind {
                        LayerType::Text => text_data,
                        _ => None,
                    },
                    mask: None,
                    clipping_mask: None,
                };
                // Insert at the host-supplied index (clamped), not pushed at end.
                self.layers = self.layers.insert_at(layer, index);
                self.finish_forward(_e);
            }
            Command::AddLayerWithState {
                id,
                name,
                width,
                height,
                index,
                transform,
                opacity,
                blend_mode,
                visible,
                locked,
                layer_type,
                shape_params,
                text_data,
                basic_adjustment,
                lock_transparency,
                lock_position,
                lock_rotation,
                mask,
                clipping_mask,
            } => {
                if self.layers.0.len() >= crate::limits::MAX_LAYER_COUNT {
                    return Err(ProtocolError {
                        code: "E_RESOURCE_LIMIT".to_string(),
                        message: format!(
                            "layer count limit ({}) exceeded",
                            crate::limits::MAX_LAYER_COUNT
                        ),
                    });
                }
                if id.is_empty() || self.layers.position_by_id(&id).is_some() {
                    return Err(ProtocolError {
                        code: "E_INVALID".to_string(),
                        message: format!("addLayerWithState id is empty or present: {}", id),
                    });
                }
                if !width.is_finite() || !height.is_finite() || width < 0.0 || height < 0.0 {
                    return Err(ProtocolError {
                        code: "E_INVALID".to_string(),
                        message: "addLayerWithState dimensions must be finite and non-negative"
                            .to_string(),
                    });
                }
                if !transform.x.is_finite()
                    || !transform.y.is_finite()
                    || !transform.scale_x.is_finite()
                    || !transform.scale_y.is_finite()
                    || !transform.rotation.is_finite()
                    || !opacity.is_finite()
                {
                    return Err(ProtocolError {
                        code: "E_INVALID".to_string(),
                        message: "addLayerWithState state must be finite".to_string(),
                    });
                }
                if let Some(adj) = &basic_adjustment
                    && (!adj.brightness.is_finite()
                        || !adj.contrast.is_finite()
                        || !adj.saturation.is_finite())
                {
                    return Err(ProtocolError {
                        code: "E_INVALID".to_string(),
                        message: "addLayerWithState adjustment must be finite".to_string(),
                    });
                }
                if matches!(layer_type.as_ref(), Some(LayerType::Shape)) && shape_params.is_none() {
                    return Err(ProtocolError {
                        code: "E_INVALID".to_string(),
                        message: "addLayerWithState shape needs shape params".to_string(),
                    });
                }
                if matches!(layer_type.as_ref(), Some(LayerType::Text)) {
                    let Some(data) = &text_data else {
                        return Err(ProtocolError {
                            code: "E_INVALID".to_string(),
                            message: "addLayerWithState text needs text data".to_string(),
                        });
                    };
                    if !data.content.is_empty() {
                        let font_px = data.font_size as f32;
                        if !data.font_size.is_finite()
                            || !font_px.is_finite()
                            || font_px <= 0.0
                            || font_px > crate::render::MAX_GLYPH_FONT_PX
                        {
                            return Err(ProtocolError {
                                code: "E_INVALID".to_string(),
                                message: "addLayerWithState text font_size must be finite and within glyph limit".to_string(),
                            });
                        }
                    }
                }
                let rid = {
                    let used: HashSet<ResourceId> =
                        self.layers.iter().filter_map(|l| l.resource_id).collect();
                    self.mint_resource(&used)
                };
                let (basic_adjustment, has_adjustments) = match basic_adjustment {
                    Some(adj) => {
                        let brightness = adj.brightness.clamp(-100.0, 100.0);
                        let contrast = adj.contrast.clamp(-100.0, 100.0);
                        let saturation = adj.saturation.clamp(-100.0, 100.0);
                        (
                            Some(crate::document::content::BasicAdjustment {
                                brightness,
                                contrast,
                                saturation,
                            }),
                            Some(brightness != 0.0 || contrast != 0.0 || saturation != 0.0),
                        )
                    }
                    None => (None, Some(false)),
                };
                let _e = self.begin_forward("Add Layer");
                let kind = layer_type.unwrap_or(LayerType::Raster);
                let layer = PtzLayer {
                    id: id.clone(),
                    name,
                    layer_type: kind.clone(),
                    visible,
                    opacity: opacity.clamp(0.0, 1.0),
                    locked,
                    is_background: None,
                    lock_transparency,
                    lock_position,
                    lock_rotation,
                    has_adjustments,
                    basic_adjustment,
                    resource_id: Some(rid),
                    blend_mode,
                    transform,
                    width,
                    height,
                    shape_params: match kind {
                        LayerType::Shape => shape_params,
                        _ => None,
                    },
                    text_data: match kind {
                        LayerType::Text => text_data,
                        _ => None,
                    },
                    mask,
                    clipping_mask,
                };
                self.layers = self.layers.insert_at(layer, index);
                self.finish_forward(_e);
            }
            Command::DeleteLayer { id } => {
                if let Some(pos) = self.layers.position_by_id(&id) {
                    let _e = self.begin_forward("Delete Layer");
                    self.layers = self.layers.removed(pos);
                    self.finish_forward(_e);
                }
            }
            _ => unreachable!("non-create/delete command reached create arm"),
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::limits::MAX_LAYER_COUNT;

    #[test]
    fn add_and_duplicate_enforce_max_layer_count() {
        let mut core = DocumentCore::new();
        for i in 0..MAX_LAYER_COUNT {
            core.apply((
                Command::AddLayer {
                    id: format!("l-{i}"),
                    name: format!("Layer {i}"),
                    width: 4.0,
                    height: 4.0,
                    index: i,
                    x: None,
                    y: None,
                    layer_type: Some(LayerType::Raster),
                    shape_params: None,
                    text_data: None,
                },
                None,
            ))
            .expect("layers up to MAX_LAYER_COUNT succeed");
        }
        let add_err = core
            .apply((
                Command::AddLayer {
                    id: "overflow-add".to_string(),
                    name: "Overflow".to_string(),
                    width: 4.0,
                    height: 4.0,
                    index: 0,
                    x: None,
                    y: None,
                    layer_type: Some(LayerType::Raster),
                    shape_params: None,
                    text_data: None,
                },
                None,
            ))
            .expect_err("201st AddLayer must be refused");
        assert_eq!(add_err.code, "E_RESOURCE_LIMIT");

        let dup_err = core
            .apply((
                Command::DuplicateLayer {
                    id: "l-0".to_string(),
                    new_id: "overflow-dup".to_string(),
                },
                None,
            ))
            .expect_err("201st DuplicateLayer must be refused");
        assert_eq!(dup_err.code, "E_RESOURCE_LIMIT");
    }

    #[test]
    fn add_layer_with_state_preserves_adjustments_and_partial_locks_across_undo_redo() {
        use crate::document::content::BasicAdjustment;

        let mut core = DocumentCore::new();
        core.apply((
            Command::AddLayerWithState {
                id: "adj-layer".to_string(),
                name: "Adjusted".to_string(),
                width: 32.0,
                height: 24.0,
                index: 0,
                transform: Transform2D {
                    x: 4.0,
                    y: 6.0,
                    scale_x: 1.5,
                    scale_y: 0.5,
                    rotation: 15.0,
                    flip_h: true,
                    flip_v: false,
                },
                opacity: 0.75,
                blend_mode: BlendMode::Multiply,
                visible: true,
                locked: false,
                layer_type: Some(LayerType::Raster),
                shape_params: None,
                text_data: None,
                basic_adjustment: Some(BasicAdjustment {
                    brightness: 150.0,
                    contrast: -20.0,
                    saturation: 10.0,
                }),
                lock_transparency: Some(true),
                lock_position: Some(true),
                lock_rotation: Some(false),
                mask: None,
                clipping_mask: None,
            },
            None,
        ))
        .expect("AddLayerWithState with adjustment and partial locks succeeds");

        let layer = core.layers.get(0).expect("layer inserted");
        assert_eq!(
            layer.basic_adjustment,
            Some(BasicAdjustment {
                brightness: 100.0,
                contrast: -20.0,
                saturation: 10.0,
            })
        );
        assert_eq!(layer.has_adjustments, Some(true));
        assert_eq!(layer.lock_transparency, Some(true));
        assert_eq!(layer.lock_position, Some(true));
        assert_eq!(layer.lock_rotation, Some(false));
        assert_eq!(core.cursor(), 1);

        core.apply((
            Command::AddLayerWithState {
                id: "zero-adj".to_string(),
                name: "ZeroAdj".to_string(),
                width: 10.0,
                height: 10.0,
                index: 0,
                transform: Transform2D {
                    x: 0.0,
                    y: 0.0,
                    scale_x: 1.0,
                    scale_y: 1.0,
                    rotation: 0.0,
                    flip_h: false,
                    flip_v: false,
                },
                opacity: 1.0,
                blend_mode: BlendMode::Normal,
                visible: true,
                locked: false,
                layer_type: Some(LayerType::Raster),
                shape_params: None,
                text_data: None,
                basic_adjustment: Some(BasicAdjustment {
                    brightness: 0.0,
                    contrast: 0.0,
                    saturation: 0.0,
                }),
                lock_transparency: None,
                lock_position: None,
                lock_rotation: None,
                mask: None,
                clipping_mask: None,
            },
            None,
        ))
        .expect("zero basic adjustment succeeds");
        assert_eq!(
            core.layers.get(0).expect("zero adj layer").has_adjustments,
            Some(false)
        );

        let err = core
            .apply((
                Command::AddLayerWithState {
                    id: "bad-adj".to_string(),
                    name: "Bad".to_string(),
                    width: 10.0,
                    height: 10.0,
                    index: 0,
                    transform: Transform2D {
                        x: 0.0,
                        y: 0.0,
                        scale_x: 1.0,
                        scale_y: 1.0,
                        rotation: 0.0,
                        flip_h: false,
                        flip_v: false,
                    },
                    opacity: 1.0,
                    blend_mode: BlendMode::Normal,
                    visible: true,
                    locked: false,
                    layer_type: Some(LayerType::Raster),
                    shape_params: None,
                    text_data: None,
                    basic_adjustment: Some(BasicAdjustment {
                        brightness: f64::NAN,
                        contrast: 0.0,
                        saturation: 0.0,
                    }),
                    lock_transparency: None,
                    lock_position: None,
                    lock_rotation: None,
                    mask: None,
                    clipping_mask: None,
                },
                None,
            ))
            .expect_err("non-finite adjustment must be rejected");
        assert_eq!(err.code, "E_INVALID");

        core.apply((Command::Undo, None)).expect("undo zero-adj");
        core.apply((Command::Undo, None)).expect("undo adj-layer");
        assert!(core.layers.0.is_empty());

        core.apply((Command::Redo, None)).expect("redo adj-layer");
        let restored = core.layers.get(0).expect("restored layer");
        assert_eq!(restored.has_adjustments, Some(true));
        assert_eq!(restored.lock_transparency, Some(true));
        assert_eq!(restored.lock_position, Some(true));
        assert_eq!(restored.lock_rotation, Some(false));
        assert_eq!(
            restored.basic_adjustment,
            Some(BasicAdjustment {
                brightness: 100.0,
                contrast: -20.0,
                saturation: 10.0,
            })
        );
    }

    #[test]
    fn ptz_layer_json_without_optional_adjustments_or_partial_locks_deserializes() {
        let json = r#"{
            "id": "legacy-1",
            "name": "Legacy",
            "type": "raster",
            "visible": true,
            "opacity": 1.0,
            "locked": false,
            "blendMode": "normal",
            "transform": {
                "x": 0.0,
                "y": 0.0,
                "scaleX": 1.0,
                "scaleY": 1.0,
                "rotation": 0.0,
                "flipH": false,
                "flipV": false
            },
            "width": 16.0,
            "height": 16.0
        }"#;
        let layer: PtzLayer =
            serde_json::from_str(json).expect("legacy layer JSON deserializes cleanly");
        assert_eq!(layer.basic_adjustment, None);
        assert_eq!(layer.lock_transparency, None);
        assert_eq!(layer.lock_position, None);
        assert_eq!(layer.lock_rotation, None);
    }
}
