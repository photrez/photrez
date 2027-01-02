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
//! The viewport renderer is resolved at startup by [`ViewportMode::resolve`]:
//! `PHOTREZ_GPU_VIEWPORT` (`0` CPU, `1` Auto) overrides the stored
//! `photrez.gpu_viewport` setting (`auto` or `cpu`), which overrides the
//! platform default (Auto on Windows, CPU elsewhere). A renderer change made
//! in Settings applies live and replaces the startup resolution for the
//! session.

pub mod adjustment;
pub mod blend;
mod clipping;
pub mod frame;
pub mod lod;
pub mod mips;
pub mod self_test;
pub mod shader_asm;
pub mod shader_cache;
pub mod shader_msl;
pub mod shader_wgsl;
pub mod tile_pool;

mod backend;
mod reference;

pub use adjustment::BasicAdjustment;
#[cfg(all(
    feature = "test-support",
    any(windows, target_os = "linux", target_os = "macos")
))]
pub use backend::create_test_device;
pub use backend::{FrameStats, GpuBackend, GpuError, PresentedTexture};
pub use blend::BlendMode;
pub use frame::{
    FrameSource, GpuLayerMask, LayerDesc, LayerTransform, MaskTileData, TileData, Viewport,
};

/// Whether this OS compiles a native GPU viewport backend (selectable via Auto/env).
pub const PLATFORM_SUPPORTS_GPU_BACKEND: bool =
    cfg!(any(windows, target_os = "linux", target_os = "macos"));

/// Whether this OS enables the native GPU viewport backend by default.
pub const PLATFORM_HAS_GPU_BACKEND: bool =
    cfg!(any(windows, target_os = "linux", target_os = "macos"));

/// Human-readable renderer label shown in About when the GPU viewport is active.
pub const BACKEND_NAME: &str = if cfg!(windows) {
    "GPU (D3D11)"
} else if cfg!(target_os = "linux") {
    "GPU (wgpu)"
} else if cfg!(target_os = "macos") {
    "GPU (Metal)"
} else {
    "CPU tile renderer"
};

/// Environment variable that overrides the viewport renderer.
pub const VIEWPORT_FLAG: &str = "PHOTREZ_GPU_VIEWPORT";
/// Environment variable that injects a failure after N composed frames.
pub const FAIL_AFTER_VAR: &str = "PHOTREZ_GPU_FAIL_AFTER";
/// Settings key that stores the viewport renderer choice.
pub const SETTINGS_KEY: &str = "photrez.gpu_viewport";

/// Which renderer the viewport should use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViewportMode {
    /// Use the GPU when the platform has a working backend, else the CPU.
    Auto,
    /// Always render on the CPU.
    Cpu,
}

impl ViewportMode {
    /// The stored form of the mode: `auto` or `cpu`.
    pub fn as_setting(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Cpu => "cpu",
        }
    }

    /// Parse a stored setting. Unknown values are no preference.
    pub fn from_setting(value: Option<&str>) -> Option<Self> {
        match value?.trim().to_ascii_lowercase().as_str() {
            "auto" => Some(Self::Auto),
            "cpu" => Some(Self::Cpu),
            _ => None,
        }
    }

    /// Whether the mode wants the GPU path.
    pub fn enabled(self) -> bool {
        matches!(self, Self::Auto)
    }

    /// Resolve the mode: environment override (`0` CPU, `1` Auto), then the
    /// stored setting, then the platform default.
    pub fn resolve(env: Option<&str>, stored: Option<&str>, platform_gpu_default: bool) -> Self {
        match env {
            Some("0") => return Self::Cpu,
            Some("1") => return Self::Auto,
            _ => {}
        }
        Self::from_setting(stored).unwrap_or(if platform_gpu_default {
            Self::Auto
        } else {
            Self::Cpu
        })
    }
}

/// Compile the shader kernels into the disk cache off the UI thread. A no-op
/// on platforms without a GPU shader cache.
pub fn prewarm_shader_cache() {
    backend::prewarm_shaders();
}

/// Whether the GPU viewport is enabled from the environment and platform
/// default alone (no stored setting).
pub fn viewport_enabled() -> bool {
    ViewportMode::resolve(
        std::env::var(VIEWPORT_FLAG).ok().as_deref(),
        None,
        PLATFORM_HAS_GPU_BACKEND,
    )
    .enabled()
}

/// The injected failure frame, when the variable holds a number.
pub fn fail_after_from_env() -> Option<u64> {
    std::env::var(FAIL_AFTER_VAR).ok()?.trim().parse().ok()
}

/// Native platform types the application needs to name at the seam.
#[cfg(windows)]
pub mod native {
    pub use windows::Win32::Graphics::Direct3D11::{
        ID3D11Device, ID3D11DeviceContext, ID3D11ShaderResourceView, ID3D11Texture2D,
    };
}

/// Native platform types the application needs to name at the seam.
#[cfg(target_os = "linux")]
pub mod native {
    pub use wgpu;
}

/// Native platform types the application needs to name at the seam.
#[cfg(target_os = "macos")]
pub mod native {
    pub use objc2::rc::Retained;
    pub use objc2::runtime::ProtocolObject;
    pub use objc2_metal::{MTLCommandQueue, MTLDevice, MTLTexture};
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_environment_flag_accepts_only_zero_and_one() {
        assert_eq!(
            ViewportMode::resolve(Some("1"), None, false),
            ViewportMode::Auto
        );
        assert_eq!(
            ViewportMode::resolve(Some("0"), None, true),
            ViewportMode::Cpu
        );
        assert_eq!(
            ViewportMode::resolve(Some("true"), None, true),
            ViewportMode::Auto,
            "an unknown value is ignored and the platform default applies"
        );
        assert_eq!(
            ViewportMode::resolve(Some(" 1"), None, false),
            ViewportMode::Cpu,
            "the flag stays exact: a padded value is not an override"
        );
        assert_eq!(
            ViewportMode::resolve(Some("yes"), None, false),
            ViewportMode::Cpu
        );
    }

    #[test]
    fn the_environment_overrides_the_stored_setting() {
        assert_eq!(
            ViewportMode::resolve(Some("0"), Some("auto"), true),
            ViewportMode::Cpu
        );
        assert_eq!(
            ViewportMode::resolve(Some("1"), Some("cpu"), false),
            ViewportMode::Auto
        );
        assert_eq!(
            ViewportMode::resolve(None, Some("cpu"), true),
            ViewportMode::Cpu
        );
        assert_eq!(
            ViewportMode::resolve(None, Some("auto"), false),
            ViewportMode::Auto
        );
    }

    #[test]
    fn the_platform_default_is_auto_on_windows_and_cpu_elsewhere() {
        assert_eq!(ViewportMode::resolve(None, None, true), ViewportMode::Auto);
        assert_eq!(ViewportMode::resolve(None, None, false), ViewportMode::Cpu);
        assert_eq!(
            ViewportMode::resolve(None, Some("junk"), true),
            ViewportMode::Auto
        );
    }

    #[test]
    fn the_stored_form_round_trips() {
        for mode in [ViewportMode::Auto, ViewportMode::Cpu] {
            assert_eq!(
                ViewportMode::from_setting(Some(mode.as_setting())),
                Some(mode)
            );
        }
        assert_eq!(
            ViewportMode::from_setting(Some(" AUTO ")),
            Some(ViewportMode::Auto)
        );
        assert_eq!(ViewportMode::from_setting(None), None);
    }

    #[test]
    fn the_public_names_are_the_contract() {
        assert_eq!(VIEWPORT_FLAG, "PHOTREZ_GPU_VIEWPORT");
        assert_eq!(FAIL_AFTER_VAR, "PHOTREZ_GPU_FAIL_AFTER");
        assert_eq!(SETTINGS_KEY, "photrez.gpu_viewport");
    }
}
