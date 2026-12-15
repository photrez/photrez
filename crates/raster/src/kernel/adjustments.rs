//! Adjustment kernels over RGBA planes: brightness, contrast and saturation in
//! straight-alpha [0,1] space. Alpha passes through unchanged.

/// Round-to-nearest with ties-to-even, matching the 8-bit channel writeback
/// the adjustment pipeline relies on.
fn to_u8_clamp(v: f64) -> u8 {
    // Clamping first keeps infinities at the edges; the cast maps NaN to 0.
    v.clamp(0.0, 255.0).round_ties_even() as u8
}

/// One call's brightness/contrast/saturation parameters, with the 256-entry
/// contrast+brightness table built once.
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

    pub fn apply(&self, data: &mut [u8]) {
        let len = data.len() - data.len() % 4;
        let sat_factor = self.sat_factor;
        for px in data[..len].as_chunks_mut::<4>().0 {
            let cr = self.levels[px[0] as usize];
            let cg = self.levels[px[1] as usize];
            let cb = self.levels[px[2] as usize];
            let lum = cr * 0.2126 + cg * 0.7152 + cb * 0.0722;
            // Kept even at saturation 0: `lum + (cr - lum) * 1.0` is not always
            // `cr` in f64, and the exhaustive differential test pins the bytes.
            px[0] = to_u8_clamp((lum + (cr - lum) * sat_factor) * 255.0);
            px[1] = to_u8_clamp((lum + (cg - lum) * sat_factor) * 255.0);
            px[2] = to_u8_clamp((lum + (cb - lum) * sat_factor) * 255.0);
        }
    }

    /// One pixel through the same arithmetic as [`Self::apply`].
    #[inline]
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

/// Basic adjustment over one RGBA plane. `brightness/contrast/saturation` are
/// in [-100, 100]; values outside that range are clamped to it before use.
pub(crate) fn apply_basic_adjustment_impl(
    data: &mut [u8],
    brightness: f64,
    contrast: f64,
    saturation: f64,
) {
    BasicAdjustmentKernel::new(brightness, contrast, saturation).apply(data);
}

pub fn apply_basic_adjustment(
    buffer: &[u8],
    brightness: f64,
    contrast: f64,
    saturation: f64,
) -> Vec<u8> {
    let mut out = buffer.to_vec();
    apply_basic_adjustment_impl(&mut out, brightness, contrast, saturation);
    out
}
