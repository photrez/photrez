//! # display - the GPUI display seam
//!
//! [`canvas_bridge`] is THE single place where `photrez-core` pixel/render
//! output becomes GPUI paint calls. Nothing else in this crate is allowed to
//! paint the canvas.
//!
//! Must not own: document state or mutation (core), widget layout
//! (`views/`), or input policy (`input_policy/`).

pub mod canvas_bridge;
pub(crate) mod gpu_viewport;
#[cfg(test)]
mod invalid_input;
