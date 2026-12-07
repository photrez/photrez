// The write/serialize half of the `.ptz` file envelope: the on-disk header and
// the per-layer bitmap keys that must stay null.

use super::PtzDocument;
use photrez_document::layer_params::ShapeFillKind;

/// The `.ptz` container format marker. `format: "photrez-ptz"` in `document.json`.
const PTZ_FORMAT: &str = "photrez-ptz";

/// The `document.json` schema version this build writes. v3 carries text and
/// shape layer metadata (they ride the layer spread). Raising it is a document
/// format change: the loader and the tracked `.ptz` fixtures have to move with
/// it in the same step, never silently.
///
/// There is a second `.ptz` writer in this crate: the `to_ptz_document_json`
/// helper in `ptz/tests/writer.rs` emits
/// `version: 4` and carries neither `viewport` nor `activeLayerId`, so a file
/// it wrote would open with the view and active layer reset and outside the
/// version this build writes. It exists only inside the test build. Deleting it is a PENDING DECISION, deliberately not taken
/// in the change that added this module. Do not wire it into a save path.
const PTZ_VERSION: u32 = 3;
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
        for layer in &mut document.layers {
            if let Some(params) = layer.shape_params.as_mut()
                && params.fill.kind == ShapeFillKind::Gradient
            {
                params.fill.kind = ShapeFillKind::Solid;
            }
        }
        let mut value = serde_json::to_value(&document).map_err(|e| e.to_string())?;
        if let serde_json::Value::Object(ref mut map) = value {
            map.insert(
                "format".to_string(),
                serde_json::Value::String(PTZ_FORMAT.to_string()),
            );
            map.insert(
                "version".to_string(),
                serde_json::Value::Number(serde_json::Number::from(PTZ_VERSION)),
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
