//! Opt-in GPU viewport compositor for Photrez.
//!
//! The crate is a leaf: it owns GPU-side resources and shader assembly, and it
//! reads the document only through the plain-data [`FrameSource`] the
//! application provides. `photrez-core` stays the single authority for
//! document pixels and history; every texture here is derived and disposable.
//!
//! The Windows backend borrows the host window's Direct3D 11 device, renders
//! into its own textures, and returns a shader resource view the application
//! paints as an external texture inside the existing single swapchain. Any
//! failure returns [`GpuError`] and the caller keeps the CPU path.
//!
//! The viewport is opt-in: [`viewport_enabled`] reads `PHOTREZ_GPU_VIEWPORT`
//! and returns false unless it is exactly `1`.

pub mod adjustment;
pub mod blend;
pub mod frame;
pub mod lod;
pub mod mips;
pub mod shader_asm;
pub mod shader_cache;
pub mod tile_pool;

mod backend;
// The reference compositor only backs the Windows D3D11 differential tests.
#[cfg(all(test, windows))]
mod reference;

pub use adjustment::BasicAdjustment;
#[cfg(all(feature = "test-support", windows))]
pub use backend::create_test_device;
pub use backend::{FrameStats, GpuBackend, GpuError, PresentedTexture};
pub use blend::BlendMode;
pub use frame::{FrameSource, LayerDesc, LayerTransform, TileData, Viewport};

/// Environment variable that opts the viewport into the GPU path.
pub const VIEWPORT_FLAG: &str = "PHOTREZ_GPU_VIEWPORT";
/// Environment variable that injects a failure after N composed frames.
pub const FAIL_AFTER_VAR: &str = "PHOTREZ_GPU_FAIL_AFTER";

/// Compile the shader kernels into the disk cache off the UI thread. A no-op
/// on platforms without a GPU backend.
pub fn prewarm_shader_cache() {
    backend::prewarm_shaders();
}

/// Whether the GPU viewport is opted in. The default is the CPU path.
pub fn viewport_enabled() -> bool {
    parse_enabled(std::env::var(VIEWPORT_FLAG).ok().as_deref())
}

/// The injected failure frame, when the variable holds a number.
pub fn fail_after_from_env() -> Option<u64> {
    std::env::var(FAIL_AFTER_VAR).ok()?.trim().parse().ok()
}

fn parse_enabled(value: Option<&str>) -> bool {
    matches!(value, Some("1"))
}

/// Native platform types the application needs to name at the seam.
#[cfg(windows)]
pub mod native {
    pub use windows::Win32::Graphics::Direct3D11::{
        ID3D11Device, ID3D11DeviceContext, ID3D11ShaderResourceView, ID3D11Texture2D,
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_exact_flag_opts_in() {
        assert!(parse_enabled(Some("1")));
        assert!(!parse_enabled(None));
        assert!(!parse_enabled(Some("0")));
        assert!(!parse_enabled(Some("true")));
        assert!(!parse_enabled(Some("yes")));
        assert!(!parse_enabled(Some(" 1")));
    }

    #[test]
    fn the_public_names_are_the_contract() {
        assert_eq!(VIEWPORT_FLAG, "PHOTREZ_GPU_VIEWPORT");
        assert_eq!(FAIL_AFTER_VAR, "PHOTREZ_GPU_FAIL_AFTER");
    }
}
