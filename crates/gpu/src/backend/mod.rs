//! Platform GPU viewport backends.

#[cfg(windows)]
mod d3d11;
#[cfg(all(windows, feature = "test-support"))]
pub use d3d11::create_test_device;
#[cfg(windows)]
pub use d3d11::{FrameStats, GpuBackend, GpuError, PresentedTexture};

#[cfg(target_os = "linux")]
mod wgpu;
#[cfg(all(target_os = "linux", feature = "test-support"))]
pub use wgpu::create_test_device;
#[cfg(target_os = "linux")]
pub use wgpu::{FrameStats, GpuBackend, GpuError, PresentedTexture};

#[cfg(target_os = "macos")]
mod metal;
#[cfg(all(target_os = "macos", feature = "test-support"))]
pub use metal::create_test_device;
#[cfg(target_os = "macos")]
pub use metal::{FrameStats, GpuBackend, GpuError, PresentedTexture};

#[cfg(windows)]
pub fn prewarm_shaders() {
    d3d11::prewarm_shaders();
}

#[cfg(not(windows))]
pub fn prewarm_shaders() {}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
mod unsupported;
#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
pub use unsupported::{FrameStats, GpuBackend, GpuError, PresentedTexture};
