//! # services - external dependencies behind traits
//!
//! Owns: the platform edges (filesystem, dialogs, OS integration) behind
//! traits so `app/` can inject them and tests can substitute them.
//!
//! Must not own: leaking concrete platform APIs into `views/` or
//! `components/`, or any domain logic (`photrez-core`).
//!
//! The headless document and file modules live in `photrez-storage`; this
//! module re-exports them under their old paths and keeps the GUI-only
//! services here.

pub use photrez_storage::{document, error, file_io, image_files, ptz_limits, save_stream};

#[allow(dead_code)]
pub(crate) mod autosave;
pub mod clipboard;
#[allow(dead_code)]
pub(crate) mod fonts;
#[allow(dead_code)]
pub(crate) mod print;
#[allow(dead_code)]
pub(crate) mod session;
pub mod settings;
pub mod window_state;
