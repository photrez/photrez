//! The platform backends. Only Windows has a native implementation.

#[cfg(windows)]
mod d3d11;
#[cfg(all(windows, feature = "test-support"))]
pub use d3d11::create_test_device;
#[cfg(windows)]
pub use d3d11::{FrameStats, GpuBackend, GpuError, PresentedTexture};

#[cfg(windows)]
pub fn prewarm_shaders() {
    d3d11::prewarm_shaders();
}

#[cfg(not(windows))]
pub fn prewarm_shaders() {}

#[cfg(not(windows))]
mod unsupported;
#[cfg(not(windows))]
pub use unsupported::{FrameStats, GpuBackend, GpuError, PresentedTexture};
