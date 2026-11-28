use super::error::next_action;
use std::path::{Path, PathBuf};

use photrez_core::document::content::{BlendMode, PtzLayer};
use photrez_core::protocol::{CONTRACT_VERSION, Command, CommandEnvelope, LockKind};

use super::error::{OperationError, map_error};
use crate::services::document::{LoadedDocument, load_document_candidate};
use crate::services::error::ServiceError;
use crate::services::file_io::RootFileIo;
use crate::services::save_stream::SaveStream;

/// Accept `#RGB`, `#RRGGBB`, and the four-byte `#RRGGBBAA` form used by
/// destructive crop's background fill.
pub(super) fn parse_rgba_hex(value: &str) -> Option<[u8; 4]> {
    if let Some(mut color) = crate::palette::parse_hex(value) {
        color[3] = 255;
        return Some(color);
    }
    let digits = value.strip_prefix('#').unwrap_or(value);
    if digits.len() != 8 || !digits.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let channel = |index: usize| u8::from_str_radix(&digits[index..index + 2], 16).ok();
    Some([channel(0)?, channel(2)?, channel(4)?, channel(6)?])
}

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
}

pub(super) fn parse_blend(value: &str) -> Option<BlendMode> {
    match value {
        "normal" => Some(BlendMode::Normal),
        "multiply" => Some(BlendMode::Multiply),
        "screen" => Some(BlendMode::Screen),
        "overlay" => Some(BlendMode::Overlay),
        "darken" => Some(BlendMode::Darken),
        "lighten" => Some(BlendMode::Lighten),
        "color-dodge" => Some(BlendMode::ColorDodge),
        "color-burn" => Some(BlendMode::ColorBurn),
        "soft-light" => Some(BlendMode::SoftLight),
        "hard-light" => Some(BlendMode::HardLight),
        "difference" => Some(BlendMode::Difference),
        "exclusion" => Some(BlendMode::Exclusion),
        _ => None,
    }
}

/// The inverse of `parse_blend`, so change records can be fed back into setters.
pub(super) fn blend_name(mode: &BlendMode) -> &'static str {
    match mode {
        BlendMode::Normal => "normal",
        BlendMode::Multiply => "multiply",
        BlendMode::Screen => "screen",
        BlendMode::Overlay => "overlay",
        BlendMode::Darken => "darken",
        BlendMode::Lighten => "lighten",
        BlendMode::ColorDodge => "color-dodge",
        BlendMode::ColorBurn => "color-burn",
        BlendMode::SoftLight => "soft-light",
        BlendMode::HardLight => "hard-light",
        BlendMode::Difference => "difference",
        BlendMode::Exclusion => "exclusion",
    }
}

pub(super) fn parse_lock(value: &str) -> Option<LockKind> {
    match value {
        "base" => Some(LockKind::Base),
        "transparency" => Some(LockKind::Transparency),
        "position" => Some(LockKind::Position),
        "rotation" => Some(LockKind::Rotation),
        _ => None,
    }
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
    let mut subset = content.clone();
    subset.layers = layers;
    let composite = photrez_core::render::compositor::composite_layers_with_font_data(
        &subset,
        &document.registry,
        Some(crate::INTER),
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
