// The persisted LAYER content: the layer type union, the blend-mode union, and
// the layer record itself.
//
// `PtzDocumentContent` (the parent module) owns the document-level content;
// this module owns everything that describes ONE layer.

use super::Transform2D;
use crate::identity::ResourceId;
use crate::layer_params::{BasicAdjustment, ShapeParams, TextData};
use serde::{Deserialize, Serialize};

/// The layer `type` union (5 values).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LayerType {
    Raster,
    Adjustment,
    Group,
    Shape,
    Text,
}

/// The 12 blend modes, with the exact strings saved documents carry.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BlendMode {
    Normal,
    Multiply,
    Screen,
    Overlay,
    Darken,
    Lighten,
    #[serde(rename = "color-dodge")]
    ColorDodge,
    #[serde(rename = "color-burn")]
    ColorBurn,
    #[serde(rename = "soft-light")]
    SoftLight,
    #[serde(rename = "hard-light")]
    HardLight,
    Difference,
    Exclusion,
}

fn default_true() -> bool {
    true
}

fn default_mask_value() -> u8 {
    255
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LayerMaskMeta {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub inverted: bool,
    #[serde(default = "default_true")]
    pub linked: bool,
    #[serde(default = "default_mask_value")]
    pub default_value: u8,
    pub width: u32,
    pub height: u32,
    pub transform: Transform2D,
}

/// PtzLayer: every persisted layer field, TYPED.
/// Pixels are NOT stored: a raster layer's two bitmap slots are represented
/// by `resource_id` (a token handle). `bitmapEpoch` is intentionally excluded
/// (transient).
impl PtzLayer {
    /// True when the layer carries adjustment values or an explicit true flag.
    /// Readers use this effective form; the stored flag stays untouched.
    pub fn is_adjusted(&self) -> bool {
        self.basic_adjustment.is_some() || self.has_adjustments == Some(true)
    }

    pub fn is_clipped(&self) -> bool {
        self.clipping_mask == Some(true)
    }

    pub fn has_active_mask(&self) -> bool {
        self.mask.as_ref().is_some_and(|mask| mask.enabled)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PtzLayer {
    pub id: String,
    pub name: String,
    #[serde(rename = "type")]
    pub layer_type: LayerType,
    pub visible: bool,
    pub opacity: f64,
    pub locked: bool,
    #[serde(default)]
    pub is_background: Option<bool>,
    #[serde(default)]
    pub lock_transparency: Option<bool>,
    #[serde(default)]
    pub lock_position: Option<bool>,
    #[serde(default)]
    pub lock_rotation: Option<bool>,
    #[serde(default)]
    pub has_adjustments: Option<bool>,
    #[serde(default)]
    pub basic_adjustment: Option<BasicAdjustment>,
    /// Token handle to the layer's pixel resource.
    /// None for non-raster layers. Replaces the two bitmap slots a raster layer
    /// carried. Absent in v3 saved files (which carry no resource tokens);
    /// deserializes to None.
    #[serde(default)]
    pub resource_id: Option<ResourceId>,
    pub blend_mode: BlendMode,
    pub transform: Transform2D,
    pub width: f64,
    pub height: f64,
    #[serde(default)]
    pub shape_params: Option<ShapeParams>,
    #[serde(default)]
    pub text_data: Option<TextData>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mask: Option<LayerMaskMeta>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clipping_mask: Option<bool>,
}
