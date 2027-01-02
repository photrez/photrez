//! CPU reference for the composite kernel, used by the differential tests.
//!
//! It follows the same formulas as the shader and the application compositor:
//! alpha-weighted bilinear sampling, the basic adjustment per source texel,
//! parallelogram edge coverage, layer mask bilinear sampling, clipping mask
//! base-alpha propagation, and 8-bit source-over.

use crate::adjustment::BasicAdjustmentKernel;
use crate::blend::{div255, source_over};
use crate::clipping::resolve_clip_plan;
use crate::frame::{CropPreview, FrameSource, GpuLayerMask, LayerDesc, Viewport};
use crate::lod::{mip_dim, select_lod};
use crate::mips::{CoarseTile, assemble};

/// Render one frame on the CPU. The output is straight-alpha RGBA8 of the
/// viewport texture size.
pub fn render(source: &dyn FrameSource, viewport: Viewport) -> Vec<u8> {
    render_with_crop(source, viewport, CropPreview::default())
}

/// [`render`] with the live Crop preview inverse applied to every fragment.
pub fn render_with_crop(
    source: &dyn FrameSource,
    viewport: Viewport,
    crop: CropPreview,
) -> Vec<u8> {
    let width = viewport.texture_width as usize;
    let height = viewport.texture_height as usize;
    let mut out = vec![0u8; width * height * 4];
    let lod = select_lod(viewport.scale());
    let plan = resolve_clip_plan(source);
    let mut clip_base_alpha: Option<Vec<u8>> = None;

    for (index, layer_plan) in plan.iter().enumerate() {
        if !layer_plan.clipped_to_base {
            clip_base_alpha = None;
        }
        if layer_plan.skip {
            continue;
        }
        if layer_plan.clipped_to_base && clip_base_alpha.is_none() {
            continue;
        }
        let desc = source.layer(index);
        let layer_lod = lod;
        let kernel = if desc.adjustment.is_zero() {
            None
        } else {
            Some(BasicAdjustmentKernel::new(
                f64::from(desc.adjustment.brightness),
                f64::from(desc.adjustment.contrast),
                f64::from(desc.adjustment.saturation),
            ))
        };
        let (coarse_x, coarse) = coarse_tiles(source, index, &desc, layer_lod);
        let prepared = PreparedLayer {
            index,
            desc,
            kernel,
            coarse_x,
            coarse: &coarse,
        };
        let mut next_base_alpha = layer_plan
            .record_base_alpha
            .then(|| vec![0u8; width * height]);

        for y in 0..height {
            for x in 0..width {
                let mut pixel = composite_layer(
                    source, &prepared, viewport, layer_lod, x as u32, y as u32, crop,
                );
                let pixel_index = y * width + x;
                if let Some(base_buf) = next_base_alpha.as_deref_mut() {
                    base_buf[pixel_index] =
                        div255(u32::from(pixel[3]) * u32::from(desc.opacity)) as u8;
                }
                if layer_plan.clipped_to_base {
                    let clip_val = clip_base_alpha
                        .as_deref()
                        .and_then(|buf| buf.get(pixel_index))
                        .copied()
                        .unwrap_or(0);
                    pixel[3] = div255(u32::from(pixel[3]) * u32::from(clip_val)) as u8;
                }
                let at = pixel_index * 4;
                let mut dst: [u8; 4] = out[at..at + 4].try_into().unwrap_or([0; 4]);
                source_over(&mut dst, pixel, u32::from(desc.opacity), desc.blend);
                out[at..at + 4].copy_from_slice(&dst);
            }
        }
        if let Some(base_buf) = next_base_alpha {
            clip_base_alpha = Some(base_buf);
        }
    }
    out
}

struct PreparedLayer<'a> {
    index: usize,
    desc: LayerDesc,
    kernel: Option<BasicAdjustmentKernel>,
    coarse_x: u32,
    coarse: &'a [Option<CoarseTile>],
}

fn coarse_tiles(
    source: &dyn FrameSource,
    index: usize,
    layer: &LayerDesc,
    lod: u32,
) -> (u32, Vec<Option<CoarseTile>>) {
    let coarse_x = mip_dim(layer.width, lod).div_ceil(256);
    let coarse_y = mip_dim(layer.height, lod).div_ceil(256);
    let mut tiles = Vec::with_capacity((coarse_x * coarse_y) as usize);
    for cy in 0..coarse_y {
        for cx in 0..coarse_x {
            tiles.push(assemble(source, index, layer, lod, cx, cy, None));
        }
    }
    (coarse_x, tiles)
}

fn sample_mask_at_doc_point(
    source: &dyn FrameSource,
    layer_index: usize,
    mask: GpuLayerMask,
    doc_x: f64,
    doc_y: f64,
) -> u8 {
    if !mask.enabled {
        return 255;
    }
    if mask.is_uniform || mask.width == 0 || mask.height == 0 {
        return mask.effective_default();
    }
    let width = f64::from(mask.width);
    let height = f64::from(mask.height);
    let (sx, sy) = mask.transform.signed_scale();
    if sx == 0.0 || sy == 0.0 {
        return mask.effective_default();
    }
    let (cx, cy) = mask.transform.centre(mask.width, mask.height);
    let theta = f64::from(mask.transform.rotation_degrees).to_radians();
    let (sin, cos) = theta.sin_cos();
    let rx = doc_x - cx;
    let ry = doc_y - cy;
    let local_x = rx * cos + ry * sin;
    let local_y = -rx * sin + ry * cos;
    let u = local_x / sx + width / 2.0;
    let v = local_y / sy + height / 2.0;
    let raw = if u < 0.0 || u >= width || v < 0.0 || v >= height {
        mask.default_value
    } else {
        let sample_x = (u - 0.5).clamp(0.0, width - 1.0);
        let sample_y = (v - 0.5).clamp(0.0, height - 1.0);
        let x0 = sample_x.floor() as u32;
        let y0 = sample_y.floor() as u32;
        let x1 = (x0 + 1).min(mask.width - 1);
        let y1 = (y0 + 1).min(mask.height - 1);
        let fx = sample_x - f64::from(x0);
        let fy = sample_y - f64::from(y0);
        let texel = |mx: u32, my: u32| -> f64 {
            let Some(tile) = source.mask_tile(layer_index, mx / 256, my / 256) else {
                return f64::from(mask.default_value);
            };
            let local_x = mx % 256;
            let local_y = my % 256;
            if local_x >= tile.width || local_y >= tile.height {
                return f64::from(mask.default_value);
            }
            let at = (local_y * tile.width + local_x) as usize;
            f64::from(tile.pixels.get(at).copied().unwrap_or(mask.default_value))
        };
        let p00 = texel(x0, y0);
        let p10 = texel(x1, y0);
        let p01 = texel(x0, y1);
        let p11 = texel(x1, y1);
        let top = p00 + (p10 - p00) * fx;
        let bottom = p01 + (p11 - p01) * fx;
        (top + (bottom - top) * fy).round().clamp(0.0, 255.0) as u8
    };
    if mask.inverted { 255 - raw } else { raw }
}

fn composite_layer(
    source: &dyn FrameSource,
    prepared: &PreparedLayer<'_>,
    viewport: Viewport,
    lod: u32,
    x: u32,
    y: u32,
    crop: CropPreview,
) -> [u8; 4] {
    let layer = &prepared.desc;
    let scale = 1u32 << lod;
    let width = layer.width as f64;
    let height = layer.height as f64;
    let (sx, sy) = layer.transform.signed_scale();
    if sx == 0.0 || sy == 0.0 {
        return [0; 4];
    }
    let (cx, cy) = layer.transform.centre(layer.width, layer.height);
    let theta = f64::from(layer.transform.rotation_degrees).to_radians();
    let cos = theta.cos();
    let sin = theta.sin();
    let mip_dims = (
        mip_dim(layer.width, lod) as f64,
        mip_dim(layer.height, lod) as f64,
    );

    let to_document = |px: f64, py: f64| {
        let (x, y) = viewport.texture_to_document(px as f32, py as f32);
        let (x, y) = crop.inverse(x, y);
        (f64::from(x), f64::from(y))
    };
    let to_layer = |doc_x: f64, doc_y: f64| {
        let rx = doc_x - cx;
        let ry = doc_y - cy;
        (
            (rx * cos + ry * sin) / sx + width / 2.0,
            (-rx * sin + ry * cos) / sy + height / 2.0,
        )
    };

    let (doc_x, doc_y) = to_document(x as f64 + 0.5, y as f64 + 0.5);
    // The pasteboard outside the document is never painted, like the shader.
    if doc_x < 0.0
        || doc_y < 0.0
        || doc_x >= f64::from(viewport.document_width)
        || doc_y >= f64::from(viewport.document_height)
    {
        return [0; 4];
    }
    let (u, v) = to_layer(doc_x, doc_y);

    let mut minimum = (f64::INFINITY, f64::INFINITY);
    let mut maximum = (f64::NEG_INFINITY, f64::NEG_INFINITY);
    for corner in 0..4 {
        let (corner_x, corner_y) = to_document(
            x as f64 + f64::from(corner & 1),
            y as f64 + f64::from((corner >> 1) & 1),
        );
        let (local_x, local_y) = to_layer(corner_x, corner_y);
        minimum = (minimum.0.min(local_x), minimum.1.min(local_y));
        maximum = (maximum.0.max(local_x), maximum.1.max(local_y));
    }
    let span = (
        (maximum.0 - minimum.0).max(1e-6),
        (maximum.1 - minimum.1).max(1e-6),
    );
    let overlap = (
        (maximum.0.min(width) - minimum.0.max(0.0)).max(0.0),
        (maximum.1.min(height) - minimum.1.max(0.0)).max(0.0),
    );
    let covered = (overlap.0 / span.0).min(overlap.1 / span.1).clamp(0.0, 1.0);
    if covered <= 0.0 {
        return [0; 4];
    }

    let texel = |mx: i64, my: i64| -> [u8; 4] {
        let mx = mx.clamp(0, mip_dims.0 as i64 - 1) as u32;
        let my = my.clamp(0, mip_dims.1 as i64 - 1) as u32;
        let (cx, cy) = (mx / 256, my / 256);
        let Some(Some(tile)) = prepared.coarse.get((cy * prepared.coarse_x + cx) as usize) else {
            return [0; 4];
        };
        let (local_x, local_y) = (mx % 256, my % 256);
        if local_x >= tile.width || local_y >= tile.height {
            return [0; 4];
        }
        let at = ((local_y * tile.width + local_x) * 4) as usize;
        let Some(bytes) = tile.pixels.get(at..at + 4) else {
            return [0; 4];
        };
        let pixel: [u8; 4] = bytes.try_into().unwrap_or([0; 4]);
        match &prepared.kernel {
            Some(kernel) => kernel.apply_pixel(pixel),
            None => pixel,
        }
    };

    let mip_x = u / f64::from(scale);
    let mip_y = v / f64::from(scale);
    let px = (mip_x - 0.5).clamp(0.0, mip_dims.0 - 1.0);
    let py = (mip_y - 0.5).clamp(0.0, mip_dims.1 - 1.0);
    let x0 = px.floor() as i64;
    let y0 = py.floor() as i64;
    let x1 = (x0 + 1).min(mip_dims.0 as i64 - 1);
    let y1 = (y0 + 1).min(mip_dims.1 as i64 - 1);
    let fx = px - x0 as f64;
    let fy = py - y0 as f64;
    let mut alpha = 0.0;
    let mut red = 0.0;
    let mut green = 0.0;
    let mut blue = 0.0;
    for (sample_x, sample_y, weight) in [
        (x0, y0, (1.0 - fx) * (1.0 - fy)),
        (x1, y0, fx * (1.0 - fy)),
        (x0, y1, (1.0 - fx) * fy),
        (x1, y1, fx * fy),
    ] {
        if weight <= 0.0 {
            continue;
        }
        let texel = texel(sample_x, sample_y);
        let sample_alpha = f64::from(texel[3]);
        alpha += weight * sample_alpha;
        red += weight * f64::from(texel[0]) * sample_alpha;
        green += weight * f64::from(texel[1]) * sample_alpha;
        blue += weight * f64::from(texel[2]) * sample_alpha;
    }
    let alpha_sum = alpha;
    if alpha_sum <= 0.0 {
        return [0; 4];
    }
    // Round the sampled alpha first, then apply coverage, like the compositor.
    let sampled_alpha = alpha_sum.round().clamp(0.0, 255.0);
    let mut alpha = (sampled_alpha * covered).round().clamp(0.0, 255.0) as u8;
    if let Some(mask) = layer.mask
        && !mask.is_identity()
    {
        let mask_val = sample_mask_at_doc_point(source, prepared.index, mask, doc_x, doc_y);
        alpha = div255(u32::from(alpha) * u32::from(mask_val)) as u8;
    }
    [
        (red / alpha_sum).round().clamp(0.0, 255.0) as u8,
        (green / alpha_sum).round().clamp(0.0, 255.0) as u8,
        (blue / alpha_sum).round().clamp(0.0, 255.0) as u8,
        alpha,
    ]
}
