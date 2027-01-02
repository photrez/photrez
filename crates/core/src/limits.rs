//! Document, archive, and image resource limits.
//!
//! The engine and the headless storage path enforce the same numbers, so they
//! are defined once here. `photrez-storage::ptz_limits` re-exports them beside
//! the archive budget that applies them.

pub const MAX_DOCUMENT_DECODED_RGBA_BYTES: u64 = 1_073_741_824;
pub const MAX_LAYER_DIMENSION: u64 = 16_384;
pub const MAX_LAYER_COUNT: usize = 200;
pub const MAX_STRUCTURAL_ENTRIES: usize = 1 + 2 * MAX_LAYER_COUNT;
pub const MAX_DOCUMENT_JSON_BYTES: u64 = 1_048_576;
pub const MAX_ARCHIVE_ENTRY_BYTES: u64 = 2_147_483_648;
/// Imported image bytes stay under a 256 MB file boundary.
pub const MAX_IMAGE_FILE_BYTES: u64 = 256 * 1024 * 1024;
