//! The CPU reference for the basic adjustment kernel.
//!
//! Mirrors `photrez-raster`'s brightness/contrast/saturation arithmetic in
//! straight-alpha space so the shader can be compared against it byte for
//! byte where the rounding allows.

/// Brightness, contrast and saturation, each in `[-100, 100]`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BasicAdjustment {
    pub brightness: f32,
    pub contrast: f32,
    pub saturation: f32,
}

impl BasicAdjustment {
    pub const NONE: BasicAdjustment = BasicAdjustment {
        brightness: 0.0,
        contrast: 0.0,
        saturation: 0.0,
    };

    /// Whether the adjustment is the identity (the compositor skips it).
    pub fn is_zero(self) -> bool {
        self.brightness == 0.0 && self.contrast == 0.0 && self.saturation == 0.0
    }
}

impl Default for BasicAdjustment {
    fn default() -> Self {
        BasicAdjustment::NONE
    }
}

fn to_u8_clamp(v: f64) -> u8 {
    v.clamp(0.0, 255.0).round_ties_even() as u8
}

/// One call's parameters with the 256-entry contrast+brightness table built
/// once.
pub struct BasicAdjustmentKernel {
    levels: [f64; 256],
    sat_factor: f64,
}

impl BasicAdjustmentKernel {
    pub fn new(brightness: f64, contrast: f64, saturation: f64) -> Self {
        let b = brightness.clamp(-100.0, 100.0);
        let c = contrast.clamp(-100.0, 100.0);
        let s = saturation.clamp(-100.0, 100.0);
        let contrast_factor = (259.0 * (c + 255.0)) / (255.0 * (259.0 - c));
        let mut levels = [0f64; 256];
        for (value, level) in levels.iter_mut().enumerate() {
            let v = value as f64 / 255.0;
            let mut cv = contrast_factor * (v - 0.5) + 0.5;
            let t = b / 100.0;
            if t >= 0.0 {
                cv = cv + (1.0 - cv) * t * 0.5;
            } else {
                let f = -t;
                cv = cv - cv * f * 0.5;
            }
            *level = cv;
        }
        Self {
            levels,
            sat_factor: 1.0 + s / 100.0,
        }
    }

    pub fn apply_pixel(&self, px: [u8; 4]) -> [u8; 4] {
        let cr = self.levels[px[0] as usize];
        let cg = self.levels[px[1] as usize];
        let cb = self.levels[px[2] as usize];
        let lum = cr * 0.2126 + cg * 0.7152 + cb * 0.0722;
        [
            to_u8_clamp((lum + (cr - lum) * self.sat_factor) * 255.0),
            to_u8_clamp((lum + (cg - lum) * self.sat_factor) * 255.0),
            to_u8_clamp((lum + (cb - lum) * self.sat_factor) * 255.0),
            px[3],
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_identity_adjustment_is_detected() {
        assert!(BasicAdjustment::NONE.is_zero());
        assert!(
            !BasicAdjustment {
                saturation: 0.5,
                ..BasicAdjustment::NONE
            }
            .is_zero()
        );
    }

    #[test]
    fn zero_adjustment_keeps_in_range_pixels() {
        let kernel = BasicAdjustmentKernel::new(0.0, 0.0, 0.0);
        assert_eq!(kernel.apply_pixel([10, 20, 30, 40]), [10, 20, 30, 40]);
        assert_eq!(kernel.apply_pixel([255, 0, 128, 255]), [255, 0, 128, 255]);
    }

    #[test]
    fn adjustment_leaves_alpha_alone_and_clamps() {
        let kernel = BasicAdjustmentKernel::new(100.0, 100.0, 100.0);
        let out = kernel.apply_pixel([200, 100, 50, 77]);
        assert_eq!(out[3], 77);
        let kernel = BasicAdjustmentKernel::new(-100.0, -100.0, -100.0);
        let out = kernel.apply_pixel([200, 100, 50, 77]);
        assert_eq!(out[3], 77);
    }
}
