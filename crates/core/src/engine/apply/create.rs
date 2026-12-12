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
                // A typed layer without its payload would save a document the
                // loader refuses on reopen.
                if matches!(layer_type.as_ref(), Some(LayerType::Shape)) && shape_params.is_none() {
                    return Err(ProtocolError {
                        code: "E_INVALID".to_string(),
                        message: "addLayer shape needs shape params".to_string(),
                    });
                }
                if matches!(layer_type.as_ref(), Some(LayerType::Text)) && text_data.is_none() {
                    return Err(ProtocolError {
                        code: "E_INVALID".to_string(),
                        message: "addLayer text needs text data".to_string(),
                    });
                }
                let rid = {
                    let used: HashSet<ResourceId> =
                        self.layers.iter().filter_map(|l| l.resource_id).collect();
                    self.mint_resource(&used)
                };
                let _e = self.begin_forward("Add Layer", std::slice::from_ref(&id));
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
            } => {
                if id.is_empty() || self.layers.position_by_id(&id).is_some() {
                    return Err(ProtocolError {
                        code: "E_INVALID".to_string(),
                        message: format!("addLayerWithState id is empty or present: {}", id),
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
                if matches!(layer_type.as_ref(), Some(LayerType::Shape)) && shape_params.is_none() {
                    return Err(ProtocolError {
                        code: "E_INVALID".to_string(),
                        message: "addLayerWithState shape needs shape params".to_string(),
                    });
                }
                if matches!(layer_type.as_ref(), Some(LayerType::Text)) && text_data.is_none() {
                    return Err(ProtocolError {
                        code: "E_INVALID".to_string(),
                        message: "addLayerWithState text needs text data".to_string(),
                    });
                }
                let rid = {
                    let used: HashSet<ResourceId> =
                        self.layers.iter().filter_map(|l| l.resource_id).collect();
                    self.mint_resource(&used)
                };
                let _e = self.begin_forward("Add Layer", std::slice::from_ref(&id));
                let kind = layer_type.unwrap_or(LayerType::Raster);
                let layer = PtzLayer {
                    id: id.clone(),
                    name,
                    layer_type: kind.clone(),
                    visible,
                    opacity,
                    locked,
                    is_background: None,
                    lock_transparency: None,
                    lock_position: None,
                    lock_rotation: None,
                    has_adjustments: Some(false),
                    basic_adjustment: None,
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
                };
                self.layers = self.layers.insert_at(layer, index);
                self.finish_forward(_e);
            }
            Command::DeleteLayer { id } => {
                if let Some(pos) = self.layers.position_by_id(&id) {
                    let _e = self.begin_forward("Delete Layer", std::slice::from_ref(&id));
                    self.layers = self.layers.removed(pos);
                    self.finish_forward(_e);
                }
            }
            _ => unreachable!("non-create/delete command reached create arm"),
        }
        Ok(())
    }
}
