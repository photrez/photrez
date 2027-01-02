//! Raster primitives: the canonical per-layer pixel owner over a sparse
//! copy-on-write tile grid, the compute kernels, the paint rasterizer and brush
//! geometry that prepare a stamp, and the independent reference copy the tests
//! compare against.
//!
//! These types hold pixels and no document state. No command, history entry, or
//! document identity reaches this package: `photrez-core` owns the registry, the
//! document store, and the byte accounting that bind them, and core may use
//! `photrez-raster`, never the reverse. The application may not depend on this
//! package: `deny.toml` keeps `photrez` on `photrez-core`.

pub mod brush;
pub mod kernel;
pub mod layer;
pub mod mask;
pub mod paint;
pub mod tile;

/// Bounded persistent `std` worker pool shared by the pixel kernels.
pub mod parallel;

// The per-layer canonical COW model is always compiled in (no feature gate):
// `PixelLayer` owns the live `StateNode`, and the document engine's pixel
// history holds the same `Arc<StateNode>` allocations.
pub mod state_node;

// The independent-copy reference module exists for tests, not for a production
// path. `photrez-core` enables `test-reference` from its dev-dependencies to
// check the sparse canon against a copy that shares no code with it; the
// shipped build compiles it out.
#[cfg(any(test, feature = "test-reference"))]
pub mod reference;

pub use layer::PixelLayer;
pub use mask::MaskLayer;

#[cfg(test)]
mod tests;
