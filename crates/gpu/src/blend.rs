//! The CPU reference for layer blending.
//!
//! This mirrors the compositor's straight-alpha source-over arithmetic and the
//! twelve blend functions exactly, so the shader differential tests compare
//! the GPU output against the same formulas the application's CPU path uses.

/// The twelve blend modes the compositor supports.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlendMode {
    Normal,
    Multiply,
    Screen,
    Overlay,
    Darken,
    Lighten,
    ColorDodge,
    ColorBurn,
    SoftLight,
    HardLight,
    Difference,
    Exclusion,
}

impl BlendMode {
    /// Every mode, in the compositor's match order.
    pub const ALL: [BlendMode; 12] = [
        BlendMode::Normal,
        BlendMode::Multiply,
        BlendMode::Screen,
        BlendMode::Overlay,
        BlendMode::Darken,
        BlendMode::Lighten,
        BlendMode::ColorDodge,
        BlendMode::ColorBurn,
        BlendMode::SoftLight,
        BlendMode::HardLight,
        BlendMode::Difference,
        BlendMode::Exclusion,
    ];

    /// Stable index used by the constant buffer and the shader switch.
    pub fn index(self) -> u32 {
        match self {
            BlendMode::Normal => 0,
            BlendMode::Multiply => 1,
            BlendMode::Screen => 2,
            BlendMode::Overlay => 3,
            BlendMode::Darken => 4,
            BlendMode::Lighten => 5,
            BlendMode::ColorDodge => 6,
            BlendMode::ColorBurn => 7,
            BlendMode::SoftLight => 8,
            BlendMode::HardLight => 9,
            BlendMode::Difference => 10,
            BlendMode::Exclusion => 11,
        }
    }

    /// The mode for an [`BlendMode::index`], if it is one.
    pub fn from_index(index: u32) -> Option<BlendMode> {
        BlendMode::ALL.get(index as usize).copied()
    }
}

/// Rounded `value / 255`, the compositor's 8-bit divide.
pub fn div255(value: u32) -> u32 {
    (value + 127) / 255
}

/// W3C compositing blend functions over non-premultiplied channels.
pub fn blend_channel(mode: BlendMode, cb: f64, cs: f64) -> f64 {
    match mode {
        BlendMode::Normal => cs,
        BlendMode::Multiply => cb * cs,
        BlendMode::Screen => cb + cs - cb * cs,
        BlendMode::Overlay => hard_light(cs, cb),
        BlendMode::Darken => cb.min(cs),
        BlendMode::Lighten => cb.max(cs),
        BlendMode::ColorDodge => {
            if cb <= 0.0 {
                0.0
            } else if cs >= 1.0 {
                1.0
            } else {
                (cb / (1.0 - cs)).min(1.0)
            }
        }
        BlendMode::ColorBurn => {
            if cb >= 1.0 {
                1.0
            } else if cs <= 0.0 {
                0.0
            } else {
                1.0 - ((1.0 - cb) / cs).min(1.0)
            }
        }
        BlendMode::SoftLight => {
            if cs <= 0.5 {
                cb - (1.0 - 2.0 * cs) * cb * (1.0 - cb)
            } else {
                let d = if cb <= 0.25 {
                    ((16.0 * cb - 12.0) * cb + 4.0) * cb
                } else {
                    cb.sqrt()
                };
                cb + (2.0 * cs - 1.0) * (d - cb)
            }
        }
        BlendMode::HardLight => hard_light(cb, cs),
        BlendMode::Difference => (cb - cs).abs(),
        BlendMode::Exclusion => cb + cs - 2.0 * cb * cs,
    }
}

fn hard_light(cb: f64, cs: f64) -> f64 {
    if cs <= 0.5 {
        2.0 * cb * cs
    } else {
        1.0 - 2.0 * (1.0 - cb) * (1.0 - cs)
    }
}

/// Straight-alpha source-over with the compositor's premultiplied 8-bit
/// rounding at each step.
pub fn source_over(dst: &mut [u8; 4], src: [u8; 4], opacity: u32, mode: BlendMode) {
    let sa = div255(src[3] as u32 * opacity);
    if sa == 0 {
        return;
    }
    if mode == BlendMode::Normal {
        if sa == 255 {
            *dst = src;
            return;
        }
        let da = dst[3] as u32;
        let inv = 255 - sa;
        let out_a = (sa + div255(da * inv)).min(255);
        for channel in 0..3 {
            let src_premul = div255(src[channel] as u32 * sa);
            let dst_premul = div255(dst[channel] as u32 * da);
            let premul = (src_premul + div255(dst_premul * inv)).min(255);
            dst[channel] = ((premul * 255 + out_a / 2) / out_a).min(255) as u8;
        }
        dst[3] = out_a as u8;
        return;
    }
    let da = dst[3] as u32;
    let inv = 255 - sa;
    let out_a = (sa + div255(da * inv)).min(255);
    if out_a == 0 {
        *dst = [0, 0, 0, 0];
        return;
    }
    let da_ratio = da as f64 / 255.0;
    for channel in 0..3 {
        let cb = dst[channel] as f64 / 255.0;
        let cs = src[channel] as f64 / 255.0;
        let blended = blend_channel(mode, cb, cs).clamp(0.0, 1.0);
        let cs_prime = ((1.0 - da_ratio) * cs + da_ratio * blended).clamp(0.0, 1.0);
        let cs_prime = (cs_prime * 255.0).round() as u32;
        let src_premul = div255(cs_prime * sa);
        let dst_premul = div255(dst[channel] as u32 * da);
        let premul = (src_premul + div255(dst_premul * inv)).min(255);
        dst[channel] = ((premul * 255 + out_a / 2) / out_a).min(255) as u8;
    }
    dst[3] = out_a as u8;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_mode_round_trips_its_index() {
        for mode in BlendMode::ALL {
            assert_eq!(BlendMode::from_index(mode.index()), Some(mode));
        }
        assert_eq!(BlendMode::from_index(12), None);
    }

    #[test]
    fn normal_source_over_matches_the_pinned_split() {
        // 50% blue over opaque red resolves to 127/128.
        let mut dst = [255, 0, 0, 255];
        source_over(&mut dst, [0, 0, 255, 128], 255, BlendMode::Normal);
        assert_eq!(dst, [127, 0, 128, 255]);
    }

    #[test]
    fn opaque_normal_source_replaces_the_destination() {
        let mut dst = [1, 2, 3, 4];
        source_over(&mut dst, [9, 8, 7, 255], 255, BlendMode::Normal);
        assert_eq!(dst, [9, 8, 7, 255]);
    }

    #[test]
    fn zero_opacity_leaves_the_destination() {
        let mut dst = [1, 2, 3, 4];
        source_over(&mut dst, [9, 8, 7, 255], 0, BlendMode::Multiply);
        assert_eq!(dst, [1, 2, 3, 4]);
    }
}
