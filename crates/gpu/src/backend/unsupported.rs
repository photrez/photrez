//! Non-Windows placeholder: the viewport stays on the CPU path.
//!
//! The opt-in GPU viewport is Windows-only until the Metal and wgpu backends
//! exist, so this build compiles without any platform dependency and reports
//! the backend as unavailable.

use crate::frame::{FrameSource, Viewport};

/// Why a GPU frame was refused.
#[derive(Debug)]
pub enum GpuError {
    UnsupportedPlatform,
}

impl std::fmt::Display for GpuError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            GpuError::UnsupportedPlatform => write!(f, "the GPU viewport is not available here"),
        }
    }
}

impl std::error::Error for GpuError {}

/// Counters for one composed frame.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FrameStats {
    pub layers: u32,
    pub passes: u32,
    pub tile_uploads: u32,
    pub tile_evictions: u64,
    pub tiles_resident: u32,
    pub mask_tile_uploads: u32,
    pub mask_tiles_resident: u32,
    pub below_cache_hit: bool,
    pub below_cache_stored: bool,
    pub uploads_deferred: bool,
}

/// The view the host would paint.
#[derive(Clone, Copy, Debug)]
pub struct PresentedTexture;

impl PresentedTexture {
    pub fn width(&self) -> u32 {
        0
    }

    pub fn height(&self) -> u32 {
        0
    }

    pub fn generation(&self) -> u64 {
        0
    }
}

/// The platform backend. Nothing to build here.
pub struct GpuBackend;

impl GpuBackend {
    pub fn unsupported() -> Self {
        Self
    }

    pub fn generation(&self) -> u64 {
        0
    }

    pub fn stats(&self) -> FrameStats {
        FrameStats::default()
    }

    pub fn compose(
        &mut self,
        _source: &dyn FrameSource,
        _viewport: Viewport,
        _active_layer: Option<usize>,
    ) -> Result<PresentedTexture, GpuError> {
        Err(GpuError::UnsupportedPlatform)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_placeholder_backend_refuses_frames() {
        let mut backend = GpuBackend::unsupported();
        assert_eq!(backend.generation(), 0);
        assert_eq!(backend.stats(), FrameStats::default());
        assert!(matches!(
            backend.compose(
                &crate::frame::tests::TestFrame::new(sample_viewport()),
                sample_viewport(),
                None
            ),
            Err(GpuError::UnsupportedPlatform)
        ));
    }

    fn sample_viewport() -> Viewport {
        Viewport {
            texture_width: 8,
            texture_height: 8,
            document_width: 8,
            document_height: 8,
            page_x: 0.0,
            page_y: 0.0,
            page_width: 8.0,
            page_height: 8.0,
        }
    }
}
