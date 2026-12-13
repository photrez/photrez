//! Adjustment kernels over RGBA planes: brightness, contrast and saturation in
//! straight-alpha [0,1] space.

// ── Basic adjustment bake  ─────────────────────────────────────────────
// Brightness/contrast/saturation bake over an RGBA plane, matching the live
// adjustment preview: all three channels work in [0,1] straight-alpha space.
// Alpha passes through unchanged.
/// Round-to-nearest with ties-to-even, matching the clamped 8-bit channel
/// writeback the adjustment pipeline relies on for the final `to_u8_clamp` write.
fn to_u8_clamp(v: f64) -> u8 {
    if !v.is_finite() {
        return 0;
    }
    if v <= 0.0 {
        return 0;
    }
    if v >= 255.0 {
        return 255;
    }
    let m = v.floor();
    let frac = v - m;
    let rounded = if frac < 0.5 {
        m
    } else if frac > 0.5 {
        m + 1.0
    } else if (m as i64) % 2 == 0 {
        m
    } else {
        m + 1.0
    };
    rounded as u8
}

/// Pure per-pixel basic adjustment. `brightness/contrast/saturation` are in
/// [-100, 100]; values outside that range are clamped to it before use.
/// private — tests live in-module.
pub(crate) fn apply_basic_adjustment_impl(
    data: &mut [u8],
    brightness: f64,
    contrast: f64,
    saturation: f64,
) {
    let b = brightness.clamp(-100.0, 100.0);
    let c = contrast.clamp(-100.0, 100.0);
    let s = saturation.clamp(-100.0, 100.0);
    let contrast_factor = (259.0 * (c + 255.0)) / (255.0 * (259.0 - c));
    let len = data.len() - data.len() % 4;
    let mut i = 0;
    while i < len {
        let r0 = data[i] as f64 / 255.0;
        let g0 = data[i + 1] as f64 / 255.0;
        let b0 = data[i + 2] as f64 / 255.0;
        let mut cr = contrast_factor * (r0 - 0.5) + 0.5;
        let mut cg = contrast_factor * (g0 - 0.5) + 0.5;
        let mut cb = contrast_factor * (b0 - 0.5) + 0.5;
        let t = b / 100.0;
        if t >= 0.0 {
            cr = cr + (1.0 - cr) * t * 0.5;
            cg = cg + (1.0 - cg) * t * 0.5;
            cb = cb + (1.0 - cb) * t * 0.5;
        } else {
            let f = -t;
            cr = cr - cr * f * 0.5;
            cg = cg - cg * f * 0.5;
            cb = cb - cb * f * 0.5;
        }
        let lum = cr * 0.2126 + cg * 0.7152 + cb * 0.0722;
        let sat_factor = 1.0 + s / 100.0;
        cr = lum + (cr - lum) * sat_factor;
        cg = lum + (cg - lum) * sat_factor;
        cb = lum + (cb - lum) * sat_factor;
        data[i] = to_u8_clamp(cr * 255.0);
        data[i + 1] = to_u8_clamp(cg * 255.0);
        data[i + 2] = to_u8_clamp(cb * 255.0);
        i += 4;
    }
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
