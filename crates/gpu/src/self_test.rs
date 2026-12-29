//! Deterministic 16x16 startup canary self-test for GPU viewport backends.
//!
//! Renders a tiny 2-layer fixture exercising asymmetric corner orientation
//! (catches Y-flip, X-flip, and R/B channel swaps), semi-transparent alpha,
//! `Multiply` blending, `BasicAdjustment`, and layer offset, then verifies
//! GPU readback against [`crate::reference::render`].

use crate::adjustment::BasicAdjustment;
use crate::blend::BlendMode;
use crate::frame::{FrameSource, LayerDesc, LayerTransform, TileData, Viewport};
use crate::reference;

pub const CANARY_SIZE: u32 = 16;
const CANARY_BYTES: usize = (CANARY_SIZE * CANARY_SIZE * 4) as usize;

/// Viewport for the 16x16 startup canary pass.
pub fn canary_viewport() -> Viewport {
    Viewport {
        texture_width: CANARY_SIZE,
        texture_height: CANARY_SIZE,
        document_width: CANARY_SIZE,
        document_height: CANARY_SIZE,
        page_x: 0.0,
        page_y: 0.0,
        page_width: CANARY_SIZE as f32,
        page_height: CANARY_SIZE as f32,
    }
}

/// Minimal 2-layer fixture used once at GPU backend startup.
pub struct CanaryFixture {
    layers: [(LayerDesc, Vec<u8>); 2],
}

impl CanaryFixture {
    pub fn new() -> Self {
        let mut base = vec![0u8; CANARY_BYTES];
        for y in 0..CANARY_SIZE {
            for x in 0..CANARY_SIZE {
                let pixel = match (x < CANARY_SIZE / 2, y < CANARY_SIZE / 2) {
                    (true, true) => [220, 40, 30, 255],
                    (false, true) => [30, 210, 50, 255],
                    (true, false) => [40, 70, 230, 255],
                    (false, false) => [235, 190, 30, 255],
                };
                let offset = ((y * CANARY_SIZE + x) * 4) as usize;
                base[offset..offset + 4].copy_from_slice(&pixel);
            }
        }

        let top_dim = 12u32;
        let mut top = vec![0u8; (top_dim * top_dim * 4) as usize];
        for y in 0..top_dim {
            for x in 0..top_dim {
                let pixel = [
                    (110 + x * 10) as u8,
                    (180 - y * 8) as u8,
                    (90 + (x + y) * 5) as u8,
                    (160 + ((x + y) % 9) * 9) as u8,
                ];
                let offset = ((y * top_dim + x) * 4) as usize;
                top[offset..offset + 4].copy_from_slice(&pixel);
            }
        }

        let base_desc = LayerDesc {
            uid: 0xCA01,
            width: CANARY_SIZE,
            height: CANARY_SIZE,
            opacity: 255,
            blend: BlendMode::Normal,
            adjustment: BasicAdjustment::NONE,
            transform: LayerTransform::IDENTITY,
        };
        let top_desc = LayerDesc {
            uid: 0xCA02,
            width: top_dim,
            height: top_dim,
            opacity: 180,
            blend: BlendMode::Multiply,
            adjustment: BasicAdjustment {
                brightness: 15.0,
                contrast: 20.0,
                saturation: -25.0,
            },
            transform: LayerTransform {
                x: 2.0,
                y: 3.0,
                scale_x: 1.0,
                scale_y: 1.0,
                rotation_degrees: 0.0,
                flip_h: false,
                flip_v: false,
            },
        };

        Self {
            layers: [(base_desc, base), (top_desc, top)],
        }
    }

    pub fn expected_rgba(&self) -> Vec<u8> {
        reference::render(self, canary_viewport())
    }
}

impl Default for CanaryFixture {
    fn default() -> Self {
        Self::new()
    }
}

impl FrameSource for CanaryFixture {
    fn layer_count(&self) -> usize {
        self.layers.len()
    }

    fn layer(&self, index: usize) -> LayerDesc {
        self.layers[index].0
    }

    fn tile(&self, layer: usize, lod: u32, tx: u32, ty: u32) -> Option<TileData<'_>> {
        if lod != 0 || tx != 0 || ty != 0 {
            return None;
        }
        let (desc, pixels) = self.layers.get(layer)?;
        Some(TileData {
            block_id: desc.uid,
            width: desc.width,
            height: desc.height,
            pixels,
        })
    }

    fn tile_block_id(&self, layer: usize, tx: u32, ty: u32) -> Option<u64> {
        if tx != 0 || ty != 0 {
            return None;
        }
        self.layers.get(layer).map(|(desc, _)| desc.uid)
    }

    fn layer_requires_complete_upload(&self, _layer: usize) -> bool {
        true
    }
}

/// Alpha-weighted `<= 1/255` display parity check matching the GPU contract.
pub fn pixel_within_parity(gpu: [u8; 4], cpu: [u8; 4]) -> bool {
    let alpha_diff = gpu[3].abs_diff(cpu[3]);
    if alpha_diff > 1 {
        return false;
    }
    (0..3).all(|channel| {
        let gpu_weighted = f64::from(gpu[channel]) * f64::from(gpu[3]) / 255.0;
        let cpu_weighted = f64::from(cpu[channel]) * f64::from(cpu[3]) / 255.0;
        let tolerance =
            1.0 + f64::from(alpha_diff) * f64::from(gpu[channel].max(cpu[channel])) / 255.0;
        (gpu_weighted - cpu_weighted).abs() <= tolerance
    })
}

/// Verify a 16x16 RGBA8 GPU readback against the CPU reference output.
pub fn verify_canary_rgba(actual: &[u8], expected: &[u8]) -> Result<(), String> {
    if expected.len() != CANARY_BYTES {
        return Err(format!(
            "expected canary buffer length {CANARY_BYTES}, got {}",
            expected.len()
        ));
    }
    if actual.len() != expected.len() {
        return Err(format!(
            "canary readback length {} != expected {}",
            actual.len(),
            expected.len()
        ));
    }
    for (index, (gpu, cpu)) in actual
        .as_chunks::<4>()
        .0
        .iter()
        .zip(expected.as_chunks::<4>().0)
        .enumerate()
    {
        if !pixel_within_parity(*gpu, *cpu) {
            let x = index as u32 % CANARY_SIZE;
            let y = index as u32 / CANARY_SIZE;
            return Err(format!(
                "canary mismatch at ({x}, {y}): gpu={gpu:?} cpu={cpu:?}"
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_and_one_step_canary_outputs_pass() {
        let fixture = CanaryFixture::new();
        let expected = fixture.expected_rgba();
        assert_eq!(expected.len(), CANARY_BYTES);
        assert!(verify_canary_rgba(&expected, &expected).is_ok());

        let mut nudged = expected.clone();
        nudged[0] = nudged[0].saturating_sub(1);
        assert!(verify_canary_rgba(&nudged, &expected).is_ok());
    }

    #[test]
    fn vertical_y_flip_is_rejected() {
        let fixture = CanaryFixture::new();
        let expected = fixture.expected_rgba();
        let row_bytes = (CANARY_SIZE * 4) as usize;
        let mut flipped = vec![0u8; CANARY_BYTES];
        for y in 0..CANARY_SIZE as usize {
            let src_row = (CANARY_SIZE as usize - 1 - y) * row_bytes;
            let dst_row = y * row_bytes;
            flipped[dst_row..dst_row + row_bytes]
                .copy_from_slice(&expected[src_row..src_row + row_bytes]);
        }
        assert!(verify_canary_rgba(&flipped, &expected).is_err());
    }

    #[test]
    fn channel_swap_and_single_pixel_error_are_rejected() {
        let fixture = CanaryFixture::new();
        let expected = fixture.expected_rgba();

        let mut swapped = expected.clone();
        for pixel in swapped.as_chunks_mut::<4>().0 {
            pixel.swap(0, 2);
        }
        assert!(verify_canary_rgba(&swapped, &expected).is_err());

        let mut off_by_two = expected.clone();
        off_by_two[0] = off_by_two[0].saturating_sub(2);
        assert!(verify_canary_rgba(&off_by_two, &expected).is_err());

        let black = vec![0u8; CANARY_BYTES];
        assert!(verify_canary_rgba(&black, &expected).is_err());
    }
}
