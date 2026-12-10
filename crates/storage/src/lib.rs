//! # photrez-storage - headless document IO and persistence
//!
//! Owns: the file boundary, archive budgets, document loading and saving, and
//! image import/export. Nothing here starts a UI or reads GPUI state; the app
//! and the headless agent both reach these modules.
//!
//! Must not own: rendering, document state, or UI preferences.

pub mod document;
pub mod error;
pub mod file_io;
pub mod image_files;
pub mod ptz_limits;
pub mod save_stream;

pub mod crop_limits;

#[cfg(test)]
mod invalid_input;
