// The write/serialize half of the `.ptz` file envelope: the on-disk header and
// the per-layer bitmap keys that must stay null.

use super::{PTZ_FORMAT, PTZ_V4_VERSION, PTZ_VERSION, PtzDocument};
use photrez_document::layer_params::ShapeFillKind;

impl PtzDocument {
    /// Serialize to the exact `document.json` bytes written into the ZIP.
    ///
    /// Appends the `photrez-ptz` / version header and the two per-layer
    /// bitmap keys (`imageBitmap`, `baseImageBitmap`). That spelling is the
    /// document-format name for a layer's pixel reference; it predates this
    /// native build and is kept so files already on disk still open. Both
    /// bitmap keys are written as a constant `null` and any value the host
    /// sent for them is discarded: the host holds live raster buffers there,
    /// and pixels belong in the ZIP (`layers/<id>.png`), never in the JSON.
    /// Writing the constant also stops a live bitmap from reaching JSON
    /// serialization, which would emit it as `{}` and make the loader treat
    /// it as a usable base image.
    pub fn to_json(&self) -> Result<String, String> {
        // `gradient` is an additive field that a version-3 reader ignores, but
        // the `kind` union is not additive: an older reader rejects the
        // `gradient` variant outright. Write a gradient fill as `solid` and
        // let the carried `gradient` definition apply it; `from_json` restores
        // the in-memory `gradient` kind on load.
        let mut document = self.clone();
        let uses_v4 = document
            .layers
            .iter()
            .any(|layer| layer.mask.is_some() || layer.clipping_mask == Some(true));
        for layer in &mut document.layers {
            if let Some(params) = layer.shape_params.as_mut()
                && params.fill.kind == ShapeFillKind::Gradient
            {
                params.fill.kind = ShapeFillKind::Solid;
            }
        }
        let version = if uses_v4 { PTZ_V4_VERSION } else { PTZ_VERSION };
        let mut value = serde_json::to_value(&document).map_err(|e| e.to_string())?;
        if let serde_json::Value::Object(ref mut map) = value {
            map.insert(
                "format".to_string(),
                serde_json::Value::String(PTZ_FORMAT.to_string()),
            );
            map.insert(
                "version".to_string(),
                serde_json::Value::Number(serde_json::Number::from(version)),
            );
            if let Some(serde_json::Value::Array(layers)) = map.get_mut("layers") {
                for layer in layers.iter_mut() {
                    if let serde_json::Value::Object(layer_map) = layer {
                        layer_map.insert("imageBitmap".to_string(), serde_json::Value::Null);
                        layer_map.insert("baseImageBitmap".to_string(), serde_json::Value::Null);
                    }
                }
            }
        }
        value.sort_all_objects();
        serde_json::to_string(&value).map_err(|e| e.to_string())
    }
}
