use super::error::next_action;
use std::path::{Path, PathBuf};

use photrez_core::document::content::{DocumentView, PtzLayer};
use photrez_core::protocol::{CONTRACT_VERSION, Command, CommandEnvelope};
use std::sync::Arc;

use super::error::{OperationError, map_error};
use photrez_storage::document::{LoadedDocument, load_document_candidate};
use photrez_storage::error::ServiceError;
use photrez_storage::file_io::RootFileIo;
use photrez_storage::save_stream::SaveStream;

/// The shared colour and protocol-name grammar lives in `photrez-core`, so the
/// headless adapter and the editor bridge cannot drift apart.
pub(crate) use photrez_core::protocol::parse_rgba_hex;
pub(super) use photrez_core::protocol::{blend_name, parse_blend, parse_lock};

pub(super) fn load(
    files: &RootFileIo,
    path: &Path,
    operation: &str,
) -> Result<(PathBuf, LoadedDocument), OperationError> {
    let input = files
        .authorize_input(path)
        .map_err(|error| map_error(&error, operation, "invalid_input"))?;
    let document = load_document_candidate(files, &input)
        .map_err(|error| map_error(&error, operation, "invalid_input"))?;
    Ok((input, document))
}

/// The shared operation surface. One instance owns roots for one process.
pub struct Agent {
    pub(super) files: RootFileIo,
    pub(super) save_stream: SaveStream,
}

impl Agent {
    pub fn new(read_roots: &[PathBuf], write_roots: &[PathBuf]) -> Result<Self, ServiceError> {
        Ok(Self {
            files: RootFileIo::new(read_roots, write_roots)?,
            save_stream: SaveStream,
        })
    }
}

pub(super) fn envelope(command: Command) -> CommandEnvelope {
    CommandEnvelope {
        contract_version: CONTRACT_VERSION,
        expected_version: None,
        command,
    }
}

pub(super) fn layer_by_id<'a>(document: &'a LoadedDocument, id: &str) -> Option<&'a PtzLayer> {
    document
        .content_snapshot()
        .and_then(|content| content.layers.iter().find(|layer| layer.id == id))
        .map(|layer| layer.as_ref())
}

pub(super) fn composite_subset(
    document: &LoadedDocument,
    layers: Vec<PtzLayer>,
    operation: &str,
) -> Result<(u32, u32, Vec<u8>), OperationError> {
    let content = document.content_snapshot().ok_or_else(|| OperationError {
        code: "internal",
        message: format!("{operation}: canonical content is missing"),
        next_action: next_action("internal"),
    })?;
    let subset_layers: Vec<Arc<PtzLayer>> = layers.into_iter().map(Arc::new).collect();
    let subset = DocumentView {
        layers: &subset_layers,
        ..content
    };
    let composite = photrez_core::render::compositor::composite_view_with_font_data(
        subset,
        &document.registry,
        Some(photrez_core::INTER),
    )
    .map_err(|error| OperationError {
        code: "internal",
        message: format!("{operation}: composite failed: {error}"),
        next_action: next_action("internal"),
    })?;
    Ok((composite.width, composite.height, composite.pixels))
}

pub(super) fn seed_pixels(
    document: &mut LoadedDocument,
    layer_id: &str,
    width: u32,
    height: u32,
    pixels: Vec<u8>,
    operation: &str,
) -> Result<(), OperationError> {
    let document_id = document.document_id().to_owned();
    document
        .registry
        .add_layer(&document_id, layer_id, width, height, pixels)
        .map_err(|error| OperationError {
            code: "internal",
            message: format!("{operation}: cannot seed merged pixels: {error}"),
            next_action: next_action("internal"),
        })
}

pub(super) fn require_new_id(
    document: &LoadedDocument,
    new_id: &str,
    operation: &str,
) -> Result<(), OperationError> {
    if new_id.is_empty() || layer_by_id(document, new_id).is_some() {
        return Err(OperationError {
            code: "invalid_input",
            message: format!("{operation}: new layer id must be non-empty and unused"),
            next_action: next_action("invalid_input"),
        });
    }
    Ok(())
}
