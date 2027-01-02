use std::collections::{HashMap, HashSet};
use std::io::{Cursor, Read, Seek};
use std::path::Path;
use std::str;

use photrez_core::document::content::{
    BlendMode, LayerType, PtzDocumentContent, PtzLayer, Transform2D,
};
use photrez_core::pixel::Document;
use photrez_core::pixel::export::{decode_png_into, png_dimensions};
use photrez_core::ptz::file::{PtzDocument, ViewportState};
use zip::ZipArchive;

use crate::error::ServiceError;
use crate::file_io::FileIo;
use crate::ptz_limits::{
    self, ArchiveBudget, MAX_ARCHIVE_ENTRY_BYTES, MAX_DOCUMENT_JSON_BYTES, MAX_LAYER_COUNT,
    MAX_LAYER_DIMENSION, MAX_STRUCTURAL_ENTRIES,
};

const PNG_SIGNATURE: &[u8; 8] = b"\x89PNG\r\n\x1a\n";

/// A detached core owner with the composited display image for the display seam.
/// Only read-only views are exposed outside this crate.
pub struct LoadedDocument {
    pub document: Document,
    pub display_width: u32,
    pub display_height: u32,
    pub display_rgba: Vec<u8>,
    session_meta: DocumentSessionMeta,
}

/// Session fields the `.ptz` envelope carries beside the document content.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct DocumentSessionMeta {
    pub active_layer_id: Option<String>,
    pub viewport: ViewportState,
}

impl LoadedDocument {
    /// ID assigned to the loaded core document.
    pub fn document_id(&self) -> &str {
        self.document.view().id
    }

    /// Borrowed PTZ content view of the loaded core document.
    pub fn content_snapshot(&self) -> photrez_core::document::content::DocumentView<'_> {
        self.document.view()
    }

    /// Editor-session fields restored from the file envelope.
    pub fn session_meta(&self) -> &DocumentSessionMeta {
        &self.session_meta
    }

    /// Record the live viewport in the session envelope. The viewport is
    /// session state, not document content: this never marks the document
    /// dirty, and a later save writes the last observed camera.
    pub fn set_viewport(&mut self, pan_x: f64, pan_y: f64, zoom: f64) {
        if !pan_x.is_finite() || !pan_y.is_finite() || !zoom.is_finite() || zoom <= 0.0 {
            return;
        }
        self.session_meta.viewport.pan_x = pan_x;
        self.session_meta.viewport.pan_y = pan_y;
        self.session_meta.viewport.zoom = zoom;
    }

    /// Borrow the composited display image as row-major RGBA.
    pub fn canonical_rgba(&self) -> (u32, u32, &[u8]) {
        (self.display_width, self.display_height, &self.display_rgba)
    }

    /// Build the one-layer document an imported raster becomes. The image is
    /// already decoded and bounded by the import service; this seeds the same
    /// core owner and file envelope a project open produces.
    pub fn imported_image(
        document_id: String,
        name: String,
        width: u32,
        height: u32,
        rgba: Vec<u8>,
    ) -> Result<Self, ServiceError> {
        Self::single_layer_document(document_id, name, width, height, rgba, None)
    }

    /// The new-document Background: one white raster layer that owns the
    /// document's layer identity and carries its locked position and
    /// rotation, so the Layers row and the Properties banner read real core
    /// state instead of seeded display flags.
    pub fn seeded_background(
        document_id: String,
        name: String,
        width: u32,
        height: u32,
        rgba: Vec<u8>,
    ) -> Result<Self, ServiceError> {
        Self::single_layer_document(document_id, name, width, height, rgba, Some(true))
    }

    fn single_layer_document(
        document_id: String,
        name: String,
        width: u32,
        height: u32,
        rgba: Vec<u8>,
        locked_transform: Option<bool>,
    ) -> Result<Self, ServiceError> {
        ptz_limits::validate_layer_id(&document_id)?;
        if width == 0 || height == 0 {
            return Err(validation("imported image dimensions must be positive"));
        }
        let expected = ptz_limits::decoded_rgba_bytes(u64::from(width), u64::from(height))?;
        let expected = usize::try_from(expected)
            .map_err(|_| resource_limit("imported image size does not fit in memory"))?;
        if rgba.len() != expected {
            return Err(validation(
                "imported pixels do not match the image dimensions",
            ));
        }

        let layer = PtzLayer {
            id: "background".to_owned(),
            name: "Background".to_owned(),
            layer_type: LayerType::Raster,
            visible: true,
            opacity: 1.0,
            locked: false,
            is_background: Some(true),
            lock_transparency: None,
            lock_position: locked_transform,
            lock_rotation: locked_transform,
            has_adjustments: None,
            basic_adjustment: None,
            resource_id: None,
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
            width: f64::from(width),
            height: f64::from(height),
            shape_params: None,
            text_data: None,
            mask: None,
            clipping_mask: None,
        };
        let content = PtzDocumentContent {
            id: document_id.clone(),
            name,
            width: f64::from(width),
            height: f64::from(height),
            layers: vec![layer],
            selection: None,
        };

        let mut document = Document::new();
        document
            .add_layer("background", width, height, rgba.clone())
            .map_err(|error| validation(format!("cannot seed imported pixels: {error}")))?;
        document
            .seed(content)
            .map_err(|error| validation(format!("cannot seed imported metadata: {error}")))?;
        Ok(Self {
            document,
            display_width: width,
            display_height: height,
            display_rgba: rgba,
            session_meta: DocumentSessionMeta::default(),
        })
    }
}

struct ArchiveEntry {
    index: usize,
    size: u64,
}

enum EntryName {
    Document,
    Layer(String),
    Mask(String),
}

struct RasterMetadata {
    id: String,
    width: u32,
    height: u32,
    entry: Option<ArchiveEntry>,
}

struct MaskMetadata {
    id: String,
    width: u32,
    height: u32,
    default_value: u8,
    entry: Option<ArchiveEntry>,
}

/// Load an approved archive as a detached candidate for the supported display boundary.
///
/// The display boundary accepts one visible, opaque, normal-blend raster with
/// an identity transform; unsupported content returns a validation gap.
pub fn load_document_candidate(
    file_io: &dyn FileIo,
    approved_path: &Path,
) -> Result<LoadedDocument, ServiceError> {
    load_document_candidate_with_progress(file_io, approved_path, &mut |_| {})
}

/// The same load, with completed-fraction updates for the loading overlay. The
/// fractions follow the real stages: archive read, validation, one step per
/// raster layer, registry seed, composite.
pub fn load_document_candidate_with_progress(
    file_io: &dyn FileIo,
    approved_path: &Path,
    progress: &mut (dyn FnMut(f32) + Send),
) -> Result<LoadedDocument, ServiceError> {
    progress(0.02);
    let archive_bytes = file_io.read_approved(approved_path, MAX_ARCHIVE_ENTRY_BYTES)?;
    progress(0.10);
    let archive_size = u64::try_from(archive_bytes.len())
        .map_err(|_| resource_limit("project archive size does not fit in file-size range"))?;
    if archive_size > MAX_ARCHIVE_ENTRY_BYTES {
        return Err(resource_limit("project archive exceeds its byte limit"));
    }

    let central_entry_count = preflight_central_directory_entry_count(&archive_bytes)?;
    let mut archive =
        ZipArchive::new(Cursor::new(archive_bytes.as_slice())).map_err(invalid_archive)?;
    if central_entry_count != archive.len() {
        return Err(validation("duplicate project archive entry names"));
    }
    if archive.has_overlapping_entries().map_err(invalid_archive)? {
        return Err(validation("project archive entries overlap"));
    }
    progress(0.15);

    let mut seen_names = HashSet::with_capacity(archive.len());
    let mut document_entry: Option<ArchiveEntry> = None;
    let mut layer_entries = HashMap::new();
    let mut mask_entries = HashMap::new();
    for index in 0..archive.len() {
        let file = archive.by_index(index).map_err(invalid_archive)?;
        if file.encrypted() || file.is_symlink() {
            return Err(validation(
                "encrypted and symbolic-link entries are not allowed",
            ));
        }
        let raw_name = file.name_raw();
        if !raw_name.is_ascii() {
            return Err(validation("project archive entry names must be ASCII"));
        }
        let name = str::from_utf8(raw_name)
            .map_err(|error| validation(format!("invalid project archive entry name: {error}")))?;
        if !seen_names.insert(name.to_owned()) {
            return Err(validation("duplicate project archive entry"));
        }
        let entry = ArchiveEntry {
            index,
            size: file.size(),
        };
        match parse_entry_name(name)? {
            EntryName::Document => document_entry = Some(entry),
            EntryName::Layer(layer_id) => {
                layer_entries.insert(layer_id, entry);
            }
            EntryName::Mask(layer_id) => {
                mask_entries.insert(layer_id, entry);
            }
        }
    }

    let document_entry =
        document_entry.ok_or_else(|| validation("project archive is missing document.json"))?;
    let mut budget = ArchiveBudget::new();
    budget.reserve_document_json(document_entry.size)?;
    let metadata_bytes = read_entry(&mut archive, &document_entry, MAX_DOCUMENT_JSON_BYTES)?;
    let metadata_json = str::from_utf8(&metadata_bytes)
        .map_err(|error| validation(format!("document.json is not UTF-8: {error}")))?;
    let document = PtzDocument::from_json_checked(metadata_json).map_err(validation)?;
    let PtzDocument {
        id,
        name,
        width,
        height,
        layers,
        active_layer_id,
        selection,
        viewport,
        ..
    } = document;
    let mut content = PtzDocumentContent {
        id,
        name,
        width,
        height,
        layers,
        selection,
    };
    // Resource tokens are live store handles, never file metadata: drop any
    // the archive carries so the engine mints fresh ones.
    for layer in &mut content.layers {
        layer.resource_id = None;
    }
    let session_meta = DocumentSessionMeta {
        active_layer_id,
        viewport,
    };

    let (rasters, masks) = validate_content(&content, layer_entries, mask_entries, &mut budget)?;
    progress(0.20);

    let mut document = Document::new();
    let raster_total = rasters.len().max(1);
    for (index, raster) in rasters.iter().enumerate() {
        let pixels = if raster.width == 0 {
            Vec::new()
        } else {
            decode_raster(
                &mut archive,
                raster.entry.as_ref().ok_or_else(|| {
                    ServiceError::Internal("validated raster has no PNG entry".into())
                })?,
                raster,
            )?
        };
        document
            .add_layer(&raster.id, raster.width, raster.height, pixels)
            .map_err(|error| validation(format!("cannot seed raster pixels: {error}")))?;
        progress(0.20 + 0.70 * ((index + 1) as f32 / raster_total as f32));
    }
    for mask in &masks {
        if let Some(entry) = &mask.entry {
            let bytes = decode_mask(&mut archive, entry, mask)?;
            document
                .add_mask_from_row_major(
                    &mask.id,
                    mask.width,
                    mask.height,
                    mask.default_value,
                    &bytes,
                )
                .map_err(|error| validation(format!("cannot seed mask pixels: {error}")))?;
        } else {
            document.add_mask_layer(&mask.id, mask.width, mask.height, mask.default_value);
        }
    }
    document
        .seed(content)
        .map_err(|error| validation(format!("cannot seed document metadata: {error}")))?;
    progress(0.95);

    let content = document.view();
    let composite = photrez_core::render::compositor::composite_view_with_font_data(
        content,
        &document,
        Some(photrez_core::INTER),
    )
    .map_err(|error| {
        gap(&format!(
            "the supported layer stack could not be rendered: {error}"
        ))
    })?;
    progress(1.0);

    Ok(LoadedDocument {
        document,
        display_width: composite.width,
        display_height: composite.height,
        display_rgba: composite.pixels,
        session_meta,
    })
}

fn parse_entry_name(name: &str) -> Result<EntryName, ServiceError> {
    if name == "document.json" {
        return Ok(EntryName::Document);
    }
    if let Some(file_name) = name.strip_prefix("layers/") {
        let Some(layer_id) = file_name.strip_suffix(".png") else {
            return Err(validation("unexpected or unsafe project archive entry"));
        };
        if layer_id.contains('/') || layer_id.contains('\\') {
            return Err(validation("unexpected or unsafe project archive entry"));
        }
        ptz_limits::validate_layer_id(layer_id)?;
        return Ok(EntryName::Layer(layer_id.to_owned()));
    }
    if let Some(file_name) = name.strip_prefix("masks/") {
        let Some(layer_id) = file_name.strip_suffix(".png") else {
            return Err(validation("unexpected or unsafe project archive entry"));
        };
        if layer_id.contains('/') || layer_id.contains('\\') {
            return Err(validation("unexpected or unsafe project archive entry"));
        }
        ptz_limits::validate_layer_id(layer_id)?;
        return Ok(EntryName::Mask(layer_id.to_owned()));
    }
    Err(validation("unexpected or unsafe project archive entry"))
}

fn validate_content(
    content: &PtzDocumentContent,
    mut layer_entries: HashMap<String, ArchiveEntry>,
    mut mask_entries: HashMap<String, ArchiveEntry>,
    budget: &mut ArchiveBudget,
) -> Result<(Vec<RasterMetadata>, Vec<MaskMetadata>), ServiceError> {
    if content.id.is_empty() {
        return Err(validation("document ID must not be empty"));
    }
    if content.layers.len() > MAX_LAYER_COUNT {
        return Err(resource_limit("project layer limit exceeded"));
    }
    let document_width = integer_dimension(content.width, MAX_LAYER_DIMENSION, "document width")?;
    let document_height =
        integer_dimension(content.height, MAX_LAYER_DIMENSION, "document height")?;
    if (document_width == 0) != (document_height == 0) {
        return Err(validation(
            "document dimensions must both be zero or nonzero",
        ));
    }

    let mut ids = HashSet::with_capacity(content.layers.len());
    let mut rasters = Vec::new();
    let mut masks = Vec::new();
    for layer in &content.layers {
        ptz_limits::validate_layer_id(&layer.id)?;
        if !ids.insert(layer.id.as_str()) {
            return Err(validation("document contains duplicate layer IDs"));
        }
        match &layer.layer_type {
            LayerType::Raster => {
                let width = integer_dimension(layer.width, MAX_LAYER_DIMENSION, "raster width")?;
                let height = integer_dimension(layer.height, MAX_LAYER_DIMENSION, "raster height")?;
                if (width == 0) != (height == 0) {
                    return Err(validation("raster dimensions must both be zero or nonzero"));
                }
                let entry = layer_entries.remove(&layer.id);
                if width == 0 {
                    if entry.is_some() {
                        return Err(validation("empty raster must not have a PNG entry"));
                    }
                    rasters.push(RasterMetadata {
                        id: layer.id.clone(),
                        width,
                        height,
                        entry: None,
                    });
                } else {
                    let entry = entry.ok_or_else(|| validation("raster PNG entry is missing"))?;
                    budget.reserve_layer(
                        &layer.id,
                        u64::from(width),
                        u64::from(height),
                        entry.size,
                    )?;
                    rasters.push(RasterMetadata {
                        id: layer.id.clone(),
                        width,
                        height,
                        entry: Some(entry),
                    });
                }
            }
            LayerType::Shape => {
                if layer.shape_params.is_none() {
                    return Err(validation("shape layer is missing its parameters"));
                }
            }
            LayerType::Text => {
                if layer.text_data.is_none() {
                    return Err(validation("text layer is missing its text data"));
                }
            }
            LayerType::Adjustment | LayerType::Group => {
                return Err(gap(
                    "the native display path supports raster, shape, and text layers",
                ));
            }
        }
        if let Some(mask_meta) = &layer.mask {
            ptz_limits::decoded_mask_bytes(
                u64::from(mask_meta.width),
                u64::from(mask_meta.height),
            )?;
            let entry = mask_entries.remove(&layer.id);
            if let Some(entry_ref) = &entry {
                budget.reserve_mask(
                    &layer.id,
                    u64::from(mask_meta.width),
                    u64::from(mask_meta.height),
                    entry_ref.size,
                )?;
            }
            masks.push(MaskMetadata {
                id: layer.id.clone(),
                width: mask_meta.width,
                height: mask_meta.height,
                default_value: mask_meta.default_value,
                entry,
            });
        }
    }
    if !layer_entries.is_empty() {
        return Err(validation(
            "project raster entries do not match raster metadata",
        ));
    }
    if !mask_entries.is_empty() {
        return Err(validation(
            "project mask entries do not match mask metadata",
        ));
    }
    Ok((rasters, masks))
}

pub(super) fn integer_dimension(
    value: f64,
    maximum: u64,
    label: &str,
) -> Result<u32, ServiceError> {
    if !value.is_finite() || value < 0.0 || value.fract() != 0.0 || value > maximum as f64 {
        return Err(validation(format!("invalid {label}")));
    }
    Ok(value as u32)
}

fn decode_raster<R: Read + Seek>(
    archive: &mut ZipArchive<R>,
    entry: &ArchiveEntry,
    raster: &RasterMetadata,
) -> Result<Vec<u8>, ServiceError> {
    let png_bytes = read_entry(archive, entry, MAX_ARCHIVE_ENTRY_BYTES)?;
    if !png_bytes.starts_with(PNG_SIGNATURE) {
        return Err(validation("raster entry does not have a PNG signature"));
    }
    let dimensions = png_dimensions(&png_bytes)
        .map_err(|error| validation(format!("invalid raster PNG header: {error}")))?;
    if (dimensions.width(), dimensions.height()) != (raster.width, raster.height) {
        return Err(validation(
            "raster PNG dimensions do not match document metadata",
        ));
    }
    let decoded_size =
        ptz_limits::decoded_rgba_bytes(u64::from(raster.width), u64::from(raster.height))?;
    let capacity = usize::try_from(decoded_size)
        .map_err(|_| resource_limit("decoded raster size does not fit in memory"))?;
    let mut pixels = vec![0; capacity];
    let decoded = decode_png_into(&png_bytes, &mut pixels)
        .map_err(|error| validation(format!("invalid raster PNG data: {error}")))?;
    if (decoded.width(), decoded.height()) != (raster.width, raster.height) {
        return Err(validation(
            "decoded raster dimensions do not match document metadata",
        ));
    }
    Ok(pixels)
}

fn decode_mask<R: Read + Seek>(
    archive: &mut ZipArchive<R>,
    entry: &ArchiveEntry,
    mask: &MaskMetadata,
) -> Result<Vec<u8>, ServiceError> {
    let png_bytes = read_entry(archive, entry, MAX_ARCHIVE_ENTRY_BYTES)?;
    if !png_bytes.starts_with(PNG_SIGNATURE) {
        return Err(validation("mask entry does not have a PNG signature"));
    }
    let dimensions = png_dimensions(&png_bytes)
        .map_err(|error| validation(format!("invalid mask PNG header: {error}")))?;
    if (dimensions.width(), dimensions.height()) != (mask.width, mask.height) {
        return Err(validation(
            "mask PNG dimensions do not match document metadata",
        ));
    }
    let decoded_size =
        ptz_limits::decoded_mask_bytes(u64::from(mask.width), u64::from(mask.height))?;
    let capacity = usize::try_from(decoded_size)
        .map_err(|_| resource_limit("decoded mask size does not fit in memory"))?;
    let mut pixels = vec![0; capacity];
    let decoded = photrez_core::pixel::export::decode_grayscale_png_into(&png_bytes, &mut pixels)
        .map_err(|error| validation(format!("invalid mask PNG data: {error}")))?;
    if (decoded.width(), decoded.height()) != (mask.width, mask.height) {
        return Err(validation(
            "decoded mask dimensions do not match document metadata",
        ));
    }
    Ok(pixels)
}

fn read_entry<R: Read + Seek>(
    archive: &mut ZipArchive<R>,
    entry: &ArchiveEntry,
    maximum: u64,
) -> Result<Vec<u8>, ServiceError> {
    if entry.size > maximum {
        return Err(resource_limit(
            "project archive entry exceeds its byte limit",
        ));
    }
    let mut file = archive.by_index(entry.index).map_err(invalid_archive)?;
    let declared_size = file.size();
    if declared_size != entry.size {
        return Err(validation("project archive entry metadata changed"));
    }
    let limit = declared_size.saturating_add(1);
    let mut bytes = Vec::new();
    file.by_ref()
        .take(limit)
        .read_to_end(&mut bytes)
        .map_err(invalid_archive)?;
    let actual_size = u64::try_from(bytes.len()).map_err(|_| {
        resource_limit("project archive entry size does not fit in file-size range")
    })?;
    if actual_size > maximum {
        return Err(resource_limit(
            "project archive entry exceeds its byte limit",
        ));
    }
    if actual_size != declared_size {
        return Err(validation(
            "project archive entry size does not match its contents",
        ));
    }
    Ok(bytes)
}

fn preflight_central_directory_entry_count(bytes: &[u8]) -> Result<usize, ServiceError> {
    const EOCD_SIGNATURE: &[u8; 4] = b"PK\x05\x06";
    const ZIP64_LOCATOR_SIGNATURE: &[u8; 4] = b"PK\x06\x07";
    const EOCD_SIZE: usize = 22;
    // zip 9.0.4 scans Zip32CentralDirectoryEnd + 4 + 65,536. Its x64 layout is
    // 32 bytes (65,572 total); 128 KiB exceeds that and narrower 32-bit layouts.
    const EOCD_SEARCH_WINDOW_BYTES: usize = 128 * 1024;

    let search_start = bytes.len().saturating_sub(EOCD_SEARCH_WINDOW_BYTES);
    let search_end = bytes
        .len()
        .checked_sub(4)
        .ok_or_else(|| validation("project archive has no end record"))?;
    let mut end_offset = None;
    for offset in search_start..=search_end {
        if bytes.get(offset..offset + 4) == Some(EOCD_SIGNATURE.as_slice())
            && end_offset.replace(offset).is_some()
        {
            return Err(validation("project archive has ambiguous end records"));
        }
    }
    let end_offset = end_offset.ok_or_else(|| validation("project archive has no end record"))?;
    // ZIP readers may retry earlier EOCDs after directory failure. Extra signatures,
    // including coincidental bytes in the comment, are rejected conservatively.
    let record_end = end_offset
        .checked_add(EOCD_SIZE)
        .filter(|end| *end <= bytes.len())
        .ok_or_else(|| validation("project archive has no valid end record"))?;
    let comment_size = read_u16(bytes, end_offset + 20)?;
    if record_end.checked_add(usize::from(comment_size)) != Some(bytes.len()) {
        return Err(validation("project archive has no valid end record"));
    }
    let disk = read_u16(bytes, end_offset + 4)?;
    let central_disk = read_u16(bytes, end_offset + 6)?;
    let disk_entries = read_u16(bytes, end_offset + 8)?;
    let total_entries = read_u16(bytes, end_offset + 10)?;
    if disk != 0 || central_disk != 0 {
        return Err(validation("multi-disk project archives are not supported"));
    }
    if disk_entries == u16::MAX || total_entries == u16::MAX {
        return Err(validation("ZIP64 project archives are not supported"));
    }
    if disk_entries != total_entries {
        return Err(validation("multi-disk project archives are not supported"));
    }
    let locator_offset = end_offset.checked_sub(20);
    if locator_offset.is_some_and(|offset| {
        bytes.get(offset..offset + 4) == Some(ZIP64_LOCATOR_SIGNATURE.as_slice())
    }) {
        return Err(validation("ZIP64 project archives are not supported"));
    }

    let entry_count = usize::from(total_entries);
    if entry_count > MAX_STRUCTURAL_ENTRIES {
        return Err(resource_limit("project archive entry limit exceeded"));
    }
    Ok(entry_count)
}

fn read_u16(bytes: &[u8], offset: usize) -> Result<u16, ServiceError> {
    let bytes: [u8; 2] = bytes
        .get(offset..offset.saturating_add(2))
        .and_then(|slice| slice.try_into().ok())
        .ok_or_else(|| validation("project archive end record is truncated"))?;
    Ok(u16::from_le_bytes(bytes))
}

fn invalid_archive(error: impl std::fmt::Display) -> ServiceError {
    validation(format!("invalid project archive: {error}"))
}

pub(super) fn validation(message: impl Into<String>) -> ServiceError {
    ServiceError::Validation(message.into())
}

pub(super) fn resource_limit(message: impl Into<String>) -> ServiceError {
    ServiceError::ResourceLimit(message.into())
}

pub(super) fn gap(message: &str) -> ServiceError {
    validation(format!("GAP: {message}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn loaded(document: Document) -> LoadedDocument {
        LoadedDocument {
            document,
            display_width: 0,
            display_height: 0,
            display_rgba: Vec::new(),
            session_meta: DocumentSessionMeta::default(),
        }
    }

    /// `live_document` reads the id from the same view it compares against, so
    /// an empty or malformed id used to pass the identity check.
    #[test]
    fn live_document_refuses_an_empty_or_invalid_canonical_id() {
        let empty = loaded(Document::new());
        assert_eq!(empty.document_id(), "");
        let error = empty
            .live_document(empty.content_snapshot())
            .expect_err("an empty canonical id must be refused");
        assert_eq!(error.code(), "E_VALIDATION");
        assert!(error.to_string().contains("must not be empty"), "{error}");

        let mut document = Document::new();
        document
            .seed(PtzDocumentContent {
                id: "not a layer id".to_owned(),
                name: "invalid".to_owned(),
                width: 0.0,
                height: 0.0,
                layers: Vec::new(),
                selection: None,
            })
            .expect("the core owner accepts any non-empty id");
        let invalid = loaded(document);
        assert_eq!(invalid.document_id(), "not a layer id");
        let error = invalid
            .live_document(invalid.content_snapshot())
            .expect_err("an invalid canonical id must be refused");
        assert_eq!(error.code(), "E_VALIDATION");
    }
}
