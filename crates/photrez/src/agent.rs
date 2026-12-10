//! Headless document operations shared by the CLI and MCP adapters.
//!
//! Core remains the only document authority. This module opens a document
//! through the production loader, applies the same command the UI uses, and
//! writes through root-only `FileIo` and no-replace publishers. It never starts
//! GPUI.
//!
//! The implementation is split by operation family. This file is a facade:
//! module declarations and re-exports only.

mod batch;
mod canvas;
mod error;
mod input;
// The live bridge maps raw JSON into the same command fields, so it shares the
// crop fill parser instead of keeping a second colour grammar.
pub(crate) use input::parse_rgba_hex;
// The live crop path runs the same budgets as the headless adapter, so both
// refuse a stack the PTZ loader would reject.
pub(crate) use canvas::{
    reject_destructive_parametric_crossings, validate_crop_decoded_bytes,
    validate_crop_layer_count, validate_crop_output_size,
};
mod layer;
mod operation;
mod result;
mod selection;
mod structural;

pub use error::OperationError;
pub use input::Agent;
pub use operation::Operation;
