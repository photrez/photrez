// The `.ptz` surface this crate exposes. The envelope, its writer and reader,
// and the shared test fixtures are owned by `photrez-format` and re-exported
// here, so callers keep one entry point. This module holds no production code.

pub use photrez_format::file;
pub use photrez_format::file::PtzDocument;
