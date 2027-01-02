// The read/parse half of the `.ptz` file envelope.

use super::{PTZ_FORMAT, PTZ_V4_VERSION, PtzDocument};
use serde::Deserialize;

/// One `document.json` payload: the header plus the typed file model.
#[derive(Deserialize)]
struct DocumentEnvelope {
    format: String,
    version: u64,
    #[serde(flatten)]
    document: PtzDocument,
}

impl PtzDocument {
    /// Parse a `document.json` payload into the typed file model.
    ///
    /// Unknown keys are ignored (a newer build's extra fields), and absent
    /// optional fields take their defaults, so a v1/v2/v3 file all parse.
    /// Malformed JSON or an out-of-contract field type returns `Err` -- the
    /// save then fails before any file is created rather than writing a
    /// document that cannot be read back.
    pub fn from_json(json: &str) -> Result<Self, String> {
        let mut document: Self = serde_json::from_str(json).map_err(|e| e.to_string())?;
        document.restore_persisted_gradient_kinds();
        Ok(document)
    }

    /// Parse `document.json` once and validate its `photrez-ptz` header.
    ///
    /// The header and the document model come from the same deserialization,
    /// so a caller that needs both does not parse the payload twice.
    pub fn from_json_checked(json: &str) -> Result<Self, String> {
        let envelope: DocumentEnvelope = serde_json::from_str(json)
            .map_err(|error| format!("invalid document.json: {error}"))?;
        if envelope.format != PTZ_FORMAT {
            return Err("unsupported document format".to_owned());
        }
        if !(1..=u64::from(PTZ_V4_VERSION)).contains(&envelope.version) {
            return Err("unsupported document version".to_owned());
        }
        let mut document = envelope.document;
        document.restore_persisted_gradient_kinds();
        Ok(document)
    }

    fn restore_persisted_gradient_kinds(&mut self) {
        // The writer stores a gradient fill as `kind: solid` plus the additive
        // `gradient` field so a version-3 reader stays compatible. Restore the
        // in-memory kind here; the core content parser applies the same rule.
        for layer in &mut self.layers {
            if let Some(params) = layer.shape_params.as_mut() {
                params.fill.restore_persisted_kind();
            }
        }
    }
}
