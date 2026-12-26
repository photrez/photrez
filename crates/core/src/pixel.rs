//! Pixel ownership: the standalone document owner and what binds pixels to a
//! document.
//!
//! `pixel::document` is the only place that owns a document's pixel buffers
//! together with its history stream, so the composition edge between the two
//! subsystems stays one-way. The test-only `pixel::byte_accounting` prices a
//! document against its history payloads, and `pixel::export` encodes and
//! decodes the image payloads the host saves.
//!
//! The buffer, tile, state-node, and kernel types these modules read are the
//! raster primitives in `crate::raster`.

#[cfg(test)]
pub mod byte_accounting;
mod document;

// The image payload codecs are owned by `photrez-format`; they work on byte
// slices and hold no document state.
pub use photrez_format::export;

#[cfg(test)]
pub use byte_accounting::{PixelStoreBytes, TileByteReport};
pub use document::{CommitPhases, Document, LayerRegionWrite};

#[cfg(test)]
mod tests;
