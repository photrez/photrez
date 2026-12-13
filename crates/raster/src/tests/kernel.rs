//! Tests for the native compute kernels.

use crate::kernel::{
    FillMaskRust, apply_basic_adjustment_impl, flood_fill_impl, gradient_fill_impl,
};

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
    let changed = flood_fill_impl(&mut img, 20, 20, 10, 10, 255, 255, 255, 255, 0, mask, true);
    assert!(changed);
    assert_eq!(&img[0..4], &[0, 0, 0, 255]);
    let c = (10 * 20 + 10) * 4;
    assert_eq!(&img[c..c + 4], &[255, 255, 255, 255]);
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

#[test]
fn invert_inplace_mutates_in_place() {
    let mut img = vec![10u8, 20, 30, 255, 40, 50, 60, 128];
    invert_inplace_impl(&mut img);
    assert_eq!(&img[0..4], &[245, 235, 225, 255]);
    assert_eq!(&img[4..8], &[215, 205, 195, 128]);
}
