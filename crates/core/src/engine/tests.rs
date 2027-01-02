// Tests for the runtime engine: the `DocumentCore` command families exercised end
// to end, plus the state and accessor half that belongs to the engine's own state
// file. They need the whole engine surface, so the shared import block lives in the
// parent `engine` module.

use super::*;
use crate::document::content::{BlendMode, LayerType, PtzLayer, Transform2D};

mod batch;
mod canvas;
mod commands;
mod contract;
mod contract_structured;
mod flatten_layers;
mod fuzz;
mod history_stream;
mod reorder;
mod reorder_history;
mod seed;
mod selection_commands;
mod structural;
mod unified_model;
mod version;

/// Test convenience for the retired inherent seeder: install a layer list and a
/// version without minting a document identity or size. The production path is
/// `DocumentCore::seed_ptz`.
pub(crate) trait SeedTestLayers {
    fn seed_test_layers(&mut self, layers: Vec<PtzLayer>, version: DocumentVersion);
}

impl SeedTestLayers for DocumentCore {
    fn seed_test_layers(&mut self, layers: Vec<PtzLayer>, version: DocumentVersion) {
        self.layers = LayerSet::from_layers(layers);
        self.version = version;
        if let Some(max_res) = self.layers.iter().filter_map(|l| l.resource_id).max() {
            self.next_resource = self.next_resource.max(max_res.saturating_add(1));
        }
    }
}

/// A minimally populated layer for tests that only care about one field.
pub(crate) fn base_layer() -> PtzLayer {
    PtzLayer {
        id: "L1".into(),
        name: "A".into(),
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
        transform: Transform2D {
            x: 0.0,
            y: 0.0,
            scale_x: 1.0,
            scale_y: 1.0,
            rotation: 0.0,
            flip_h: false,
            flip_v: false,
        },
        width: 0.0,
        height: 0.0,
        shape_params: None,
        text_data: None,
        mask: None,
        clipping_mask: None,
    }
}

/// A named layer with an explicit pixel-resource token.
pub(crate) fn layer_with(id: &str, name: &str, resource_id: ResourceId) -> PtzLayer {
    PtzLayer {
        id: id.into(),
        name: name.into(),
        resource_id: Some(resource_id),
        ..base_layer()
    }
}
