//! Tests for the native compute kernels.

use crate::kernel::{
    FillMaskRust, MaskRegion, apply_basic_adjustment_impl, flood_fill_impl, gradient_fill_impl,
};

/// The channel writeback rounding, copied so the oracle stays at the old
/// behaviour if the production helper changes.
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

fn invert_inplace_impl(data: &mut [u8]) {
    let len = data.len() - data.len() % 4;
    let mut i = 0;
    while i < len {
        data[i] = 255 - data[i];
        data[i + 1] = 255 - data[i + 1];
        data[i + 2] = 255 - data[i + 2];
        i += 4;
    }
}

fn solid(w: usize, h: usize, r: u8, g: u8, b: u8, a: u8) -> Vec<u8> {
    let mut v = vec![0u8; w * h * 4];
    for i in 0..w * h {
        let o = i * 4;
        v[o] = r;
        v[o + 1] = g;
        v[o + 2] = b;
        v[o + 3] = a;
    }
    v
}

#[test]
fn contiguous_fills_uniform_image() {
    let mut img = solid(10, 10, 0, 0, 0, 255);
    let changed = flood_fill_impl(&mut img, 10, 10, 0, 0, 255, 0, 0, 255, 0, None, true);
    assert!(changed);
    assert_eq!(&img[0..4], &[255, 0, 0, 255]);
    assert_eq!(&img[img.len() - 4..], &[255, 0, 0, 255]);
}

#[test]
fn noop_when_start_equals_fill() {
    let mut img = solid(10, 10, 255, 0, 0, 255);
    let changed = flood_fill_impl(&mut img, 10, 10, 0, 0, 255, 0, 0, 255, 0, None, true);
    assert!(!changed);
}

#[test]
fn tolerance_zero_only_exact_match_region() {
    let mut img = solid(10, 10, 0, 255, 0, 255);
    for y in 8..10 {
        for x in 8..10 {
            let o = (y * 10 + x) * 4;
            img[o] = 255;
            img[o + 1] = 0;
            img[o + 2] = 0;
        }
    }
    let changed = flood_fill_impl(&mut img, 10, 10, 0, 0, 0, 0, 255, 255, 0, None, true);
    assert!(changed);
    for y in 8..10 {
        for x in 8..10 {
            let o = (y * 10 + x) * 4;
            assert_eq!(&img[o..o + 4], &[255, 0, 0, 255]);
        }
    }
    assert_eq!(&img[0..4], &[0, 0, 255, 255]);
}

#[test]
fn ellipse_mask_only_fills_inside() {
    let mut img = solid(20, 20, 0, 0, 0, 255);
    let mask = Some(FillMaskRust {
        x: 0,
        y: 0,
        w: 20,
        h: 20,
        shape: 1,
        inverted: false,
    });
    let changed = flood_fill_impl(
        &mut img,
        20,
        20,
        10,
        10,
        255,
        255,
        255,
        255,
        0,
        mask.map(MaskRegion::Box),
        true,
    );
    assert!(changed);
    assert_eq!(&img[0..4], &[0, 0, 0, 255]);
    let c = (10 * 20 + 10) * 4;
    assert_eq!(&img[c..c + 4], &[255, 255, 255, 255]);
}

#[test]
fn exact_mask_limits_traversal() {
    let mut img = solid(5, 3, 0, 0, 0, 255);
    // Everything except column 2 is allowed.
    let allowed = |x: i32, _y: i32| x != 2;
    let changed = flood_fill_impl(
        &mut img,
        5,
        3,
        0,
        1,
        255,
        0,
        0,
        255,
        0,
        Some(MaskRegion::Exact(&allowed)),
        true,
    );
    assert!(changed);
    for y in 0..3 {
        for x in 0..5 {
            let at = ((y * 5 + x) * 4) as usize;
            let expected: [u8; 4] = if x < 2 {
                [255, 0, 0, 255]
            } else {
                [0, 0, 0, 255]
            };
            assert_eq!(&img[at..at + 4], &expected, "({x}, {y})");
        }
    }
}

#[test]
fn contiguous_fill_matches_a_naive_reference_with_a_rotated_mask() {
    let (width, height) = (23usize, 17usize);
    let mut source = Vec::with_capacity(width * height * 4);
    for y in 0..height {
        for x in 0..width {
            let stripe = (x + 2 * y) % 7 == 0;
            source.extend_from_slice(&[
                if stripe { 40 } else { 0 },
                (x % 5) as u8 * 20,
                (y % 3) as u8 * 30,
                255,
            ]);
        }
    }
    // A rotated ellipse exercises a mask that is not axis-aligned.
    let allowed = |x: i32, y: i32| {
        let (dx, dy) = (x as f64 - 11.0, y as f64 - 8.0);
        let (sin, cos) = 0.6f64.sin_cos();
        let local_x = dx * cos + dy * sin;
        let local_y = -dx * sin + dy * cos;
        (local_x / 9.0).powi(2) + (local_y / 5.0).powi(2) <= 1.0
    };
    let mut filled = source.clone();
    let changed = flood_fill_impl(
        &mut filled,
        width,
        height,
        11,
        8,
        9,
        8,
        7,
        255,
        0,
        Some(MaskRegion::Exact(&allowed)),
        true,
    );
    assert!(changed, "the rotated mask has matching pixels");

    let start = (8 * width + 11) * 4;
    let seed = source[start..start + 4].to_vec();
    let mut expected = source.clone();
    let mut seen = std::collections::HashSet::new();
    let mut queue = std::collections::VecDeque::from([(11usize, 8usize)]);
    while let Some((x, y)) = queue.pop_front() {
        if !seen.insert((x, y)) || !allowed(x as i32, y as i32) {
            continue;
        }
        let at = (y * width + x) * 4;
        if source[at..at + 4] != seed {
            continue;
        }
        expected[at..at + 4].copy_from_slice(&[9, 8, 7, 255]);
        let neighbours = [
            (x.wrapping_sub(1), y),
            (x + 1, y),
            (x, y.wrapping_sub(1)),
            (x, y + 1),
        ];
        for (nx, ny) in neighbours {
            if nx < width && ny < height {
                queue.push_back((nx, ny));
            }
        }
    }
    assert_eq!(filled, expected, "the bounded fill matches plain BFS");
}

#[test]
fn global_replace_fills_all_matching() {
    let mut img = solid(10, 10, 0, 0, 0, 255);
    img[5 * 4 + 1] = 100;
    let changed = flood_fill_impl(&mut img, 10, 10, 0, 0, 255, 255, 255, 255, 0, None, false);
    assert!(changed);
    for i in 0..10 * 10 {
        let o = i * 4;
        if o == 5 * 4 {
            continue;
        }
        assert_eq!(&img[o..o + 4], &[255, 255, 255, 255]);
    }
}

#[test]
fn linear_gradient_interpolates_endpoints() {
    let mut img = solid(10, 1, 0, 0, 0, 255);
    let stops = vec![(0.0, 0u8, 0, 0, 255), (1.0, 255u8, 255, 255, 255)];
    let changed = gradient_fill_impl(&mut img, 10, 1, 0, 0.0, 0.0, 9.0, 0.0, &stops, None);
    assert!(changed);
    assert_eq!(&img[0..4], &[0, 0, 0, 255]);
    assert_eq!(&img[36..40], &[255, 255, 255, 255]);
}

#[test]
fn radial_gradient_fills_center() {
    let mut img = solid(10, 10, 0, 0, 0, 255);
    let stops = vec![(0.0, 255u8, 255, 255, 255), (1.0, 0u8, 0, 0, 255)];
    let changed = gradient_fill_impl(&mut img, 10, 10, 1, 4.5, 4.5, 5.5, 5.5, &stops, None);
    assert!(changed);
    let c = (4 * 10 + 4) * 4;
    assert!(img[c] > img[0]);
    assert_eq!(&img[0..4], &[0, 0, 0, 255]);
}

#[test]
fn fewer_than_two_stops_is_noop() {
    let mut img = solid(10, 10, 100, 100, 100, 255);
    let stops = vec![(0.0, 255u8, 0, 0, 255)];
    let changed = gradient_fill_impl(&mut img, 10, 10, 0, 0.0, 0.0, 9.0, 0.0, &stops, None);
    assert!(!changed);
}

#[test]
fn identity_adjustment_is_noop() {
    let mut img = vec![10u8, 20, 30, 255, 40, 50, 60, 128];
    apply_basic_adjustment_impl(&mut img, 0.0, 0.0, 0.0);
    assert_eq!(img, vec![10u8, 20, 30, 255, 40, 50, 60, 128]);
}

#[test]
fn full_brightness_lifts_black_to_midgray() {
    let mut img = vec![0u8, 0, 0, 255];
    apply_basic_adjustment_impl(&mut img, 100.0, 0.0, 0.0);
    // t=1, cr = (1-0)*0.5 = 0.5 -> 127.5 -> tie -> 128
    assert_eq!(&img[0..3], &[128, 128, 128]);
    assert_eq!(img[3], 255);
}

#[test]
fn full_saturation_keeps_pure_red() {
    let mut img = vec![255u8, 0, 0, 255];
    apply_basic_adjustment_impl(&mut img, 0.0, 0.0, 100.0);
    assert_eq!(&img[0..4], &[255, 0, 0, 255]);
}

#[test]
fn contrast_changes_midtone() {
    let mut img = vec![200u8, 100, 50, 255];
    apply_basic_adjustment_impl(&mut img, 0.0, 50.0, 0.0);
    assert_ne!(&img[0..3], &[200, 100, 50]);
}

/// The pre-LUT per-pixel loop, kept verbatim as the parity oracle.
fn reference_adjustment(data: &mut [u8], brightness: f64, contrast: f64, saturation: f64) {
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

/// Every 8-bit channel value against every parameter edge, compared with the
/// pre-LUT loop byte for byte.
#[test]
fn adjustment_lut_matches_the_per_pixel_formula_on_every_channel_value() {
    let edges = [-100.0, -37.5, 0.0, 12.5, 100.0];
    for brightness in edges {
        for contrast in edges {
            for saturation in edges {
                for value in 0..=255u8 {
                    let input = [value, 255 - value, value.wrapping_mul(7), 255];
                    let mut got = input;
                    apply_basic_adjustment_impl(&mut got, brightness, contrast, saturation);
                    let mut want = input;
                    reference_adjustment(&mut want, brightness, contrast, saturation);
                    assert_eq!(
                        got, want,
                        "params {brightness},{contrast},{saturation} input {input:?}"
                    );
                }
            }
        }
    }
}

/// The full 2^24 colour-triple sweep behind the channel-value test. Ignored
/// because it costs minutes; run it when the adjustment kernel changes:
///   cargo test -p photrez-raster --lib zero_saturation -- --ignored --nocapture
#[test]
#[ignore = "exhaustive 2^24 sweep: run when changing the adjustment kernel"]
fn adjustment_lut_is_exact_over_all_rgb_triples() {
    let params = [
        (0.0, 0.0, 0.0),
        (37.5, -12.25, 0.0),
        (-100.0, 100.0, 0.0),
        (100.0, -100.0, 0.0),
        (-45.5, 33.25, 0.0),
    ];
    for (brightness, contrast, saturation) in params {
        for red in 0..=255u8 {
            for green in 0..=255u8 {
                for blue in 0..=255u8 {
                    let input = [red, green, blue, 200];
                    let mut got = input;
                    apply_basic_adjustment_impl(&mut got, brightness, contrast, saturation);
                    let mut want = input;
                    reference_adjustment(&mut want, brightness, contrast, saturation);
                    assert_eq!(
                        got, want,
                        "params {brightness},{contrast},{saturation} input {input:?}"
                    );
                }
            }
        }
    }
}

#[test]
fn invert_inplace_mutates_in_place() {
    let mut img = vec![10u8, 20, 30, 255, 40, 50, 60, 128];
    invert_inplace_impl(&mut img);
    assert_eq!(&img[0..4], &[245, 235, 225, 255]);
    assert_eq!(&img[4..8], &[215, 205, 195, 128]);
}
