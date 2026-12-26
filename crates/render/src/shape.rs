//! Shape rasterizer: `ShapeParams` -> RGBA bitmap.
//!
//! Draws ten shape kinds with a solid or gradient fill, a centered stroke,
//! round caps and joins, and anti-aliasing. `tiny-skia` is the backend, so the
//! fill/stroke pipeline produces Skia-compatible geometry.

use std::f64::consts::PI;

use tiny_skia::{
    Color, FillRule, GradientStop, LineCap, LineJoin, LinearGradient, Paint, Path, PathBuilder,
    Pixmap, Point, RadialGradient, Rect, Shader, SpreadMode, Stroke, Transform,
};

use photrez_document::layer_params::{
    ShapeFillKind, ShapeGradient, ShapeGradientKind, ShapeKind, ShapeParams,
};

const MIN_STROKE_WIDTH: f64 = 1.0;
const MAX_SHAPE_DIM: f64 = 16_384.0;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RasterizedShape {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

#[cfg(test)]
thread_local! {
    #[allow(
        clippy::missing_const_for_thread_local,
        reason = "the initializer already uses a const block"
    )]
    static RASTERIZE_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
pub(crate) fn rasterize_calls() -> usize {
    RASTERIZE_CALLS.with(std::cell::Cell::get)
}

#[cfg(test)]
pub(crate) fn reset_rasterize_calls() {
    RASTERIZE_CALLS.with(|calls| calls.set(0));
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ShapeError {
    InvalidDimensions,
    InvalidColor,
    InvalidGradient,
    EmptyPath,
    Allocation,
}

pub(crate) fn shape_render_margin(params: &ShapeParams) -> f64 {
    let implicit_line_arrow = params.kind == ShapeKind::Line && params.arrow_head;
    if !params.stroke.enabled && !implicit_line_arrow {
        return 0.0;
    }
    let stroke_width = params.stroke.width.max(MIN_STROKE_WIDTH);
    if params.kind != ShapeKind::Line {
        return stroke_width;
    }
    let cap = stroke_width;
    if !params.arrow_head {
        return cap;
    }
    let head = (stroke_width * 3.0).max(8.0);
    cap.max(head)
}

fn shape_bitmap_geometry(params: &ShapeParams) -> Result<(u32, u32, f64), ShapeError> {
    if !params.width.is_finite()
        || !params.height.is_finite()
        || !params.radius.is_finite()
        || !params.stroke.width.is_finite()
    {
        return Err(ShapeError::InvalidDimensions);
    }

    let valid = if params.kind == ShapeKind::Line {
        params.width > 0.0 || params.height > 0.0
    } else {
        params.width > 0.0 && params.height > 0.0
    };
    if !valid {
        return Err(ShapeError::InvalidDimensions);
    }

    let margin = shape_render_margin(params);
    let width = bitmap_dimension(params.width + margin * 2.0);
    let height = bitmap_dimension(params.height + margin * 2.0);
    Ok((width, height, margin))
}

pub(crate) fn shape_bitmap_dimensions(params: &ShapeParams) -> Result<(u32, u32), ShapeError> {
    let (width, height, _) = shape_bitmap_geometry(params)?;
    Ok((width, height))
}

/// Scale every document-space length for a display-size preview.
fn scaled_shape_params(params: &ShapeParams, scale: f64) -> ShapeParams {
    let mut scaled = params.clone();
    // shortcut: stroke width clamps at 1 bitmap px, upgrade if low-zoom previews need exact thin strokes.
    scaled.width *= scale;
    scaled.height *= scale;
    scaled.radius *= scale;
    scaled.stroke.width *= scale;
    if let Some(gradient) = scaled.fill.gradient.as_mut() {
        gradient.start[0] *= scale;
        gradient.start[1] *= scale;
        gradient.end[0] *= scale;
        gradient.end[1] *= scale;
        gradient.radius *= scale;
    }
    scaled
}

/// Rasterize at `scale`; the caller stretches the smaller bitmap back over the document rect.
pub(crate) fn rasterize_shape_scaled(
    params: &ShapeParams,
    scale: f64,
) -> Result<RasterizedShape, ShapeError> {
    if !scale.is_finite() || scale <= 0.0 || scale >= 1.0 {
        return rasterize_shape(params);
    }
    rasterize_shape(&scaled_shape_params(params, scale))
}

/// Build a shape-local gradient shader. Callers that fill through `fill_path`
/// pass unit scale and zero margin: tiny-skia applies the fill transform to
/// both the path and the shader, so pre-scaling here would transform twice.
/// Direct bitmap fills call with an identity transform.
fn gradient_shader(
    gradient: &ShapeGradient,
    scale: f32,
    margin: f32,
) -> Result<Shader<'static>, ShapeError> {
    if gradient.stops.len() < 2
        || !gradient.start.iter().all(|value| value.is_finite())
        || !gradient.end.iter().all(|value| value.is_finite())
        || !gradient.radius.is_finite()
    {
        return Err(ShapeError::InvalidGradient);
    }
    let mut stops = Vec::with_capacity(gradient.stops.len());
    for stop in &gradient.stops {
        if !stop.position.is_finite() || !(0.0..=1.0).contains(&stop.position) {
            return Err(ShapeError::InvalidGradient);
        }
        let color = parse_hex_color(&stop.color).ok_or(ShapeError::InvalidGradient)?;
        stops.push(GradientStop::new(
            stop.position as f32,
            Color::from_rgba8(color[0], color[1], color[2], color[3]),
        ));
    }
    let offset = margin * scale;
    let start = Point::from_xy(
        gradient.start[0] as f32 * scale + offset,
        gradient.start[1] as f32 * scale + offset,
    );
    let end = Point::from_xy(
        gradient.end[0] as f32 * scale + offset,
        gradient.end[1] as f32 * scale + offset,
    );
    match gradient.kind {
        ShapeGradientKind::Linear => {
            LinearGradient::new(start, end, stops, SpreadMode::Pad, Transform::identity())
                .ok_or(ShapeError::InvalidGradient)
        }
        ShapeGradientKind::Radial => {
            if gradient.radius <= 0.0 {
                return Err(ShapeError::InvalidGradient);
            }
            // The Gradient tool's `start` is the centre and `radius` is the
            // outer edge. A coincident end makes tiny-skia build a true radial:
            // a two-point conical gradient masks pixels when the radius is
            // shorter than the start-to-end distance, so Pad stops leave gaps.
            RadialGradient::new(
                start,
                start,
                gradient.radius as f32 * scale,
                stops,
                SpreadMode::Pad,
                Transform::identity(),
            )
            .ok_or(ShapeError::InvalidGradient)
        }
    }
}

/// Fill a full bitmap with a gradient. This is the raster half of the canvas
/// Gradient tool: the agent seeds it as a raster layer instead of painting
/// through the live canvas.
pub(crate) fn rasterize_gradient(
    width: f64,
    height: f64,
    gradient: &ShapeGradient,
) -> Result<RasterizedShape, ShapeError> {
    if !width.is_finite() || !height.is_finite() || width <= 0.0 || height <= 0.0 {
        return Err(ShapeError::InvalidDimensions);
    }
    let width = bitmap_dimension(width);
    let height = bitmap_dimension(height);
    let shader = gradient_shader(gradient, 1.0, 0.0)?;
    let mut pixmap = Pixmap::new(width, height).ok_or(ShapeError::Allocation)?;
    let rect = Rect::from_xywh(0.0, 0.0, width as f32, height as f32)
        .ok_or(ShapeError::InvalidDimensions)?;
    let paint = Paint {
        shader,
        force_hq_pipeline: true,
        ..Default::default()
    };
    pixmap.fill_rect(rect, &paint, Transform::identity(), None);
    Ok(RasterizedShape {
        width,
        height,
        pixels: downsample(&pixmap, width, height, 1),
    })
}

pub(crate) fn rasterize_shape(params: &ShapeParams) -> Result<RasterizedShape, ShapeError> {
    #[cfg(test)]
    RASTERIZE_CALLS.with(|calls| calls.set(calls.get() + 1));
    let is_line = params.kind == ShapeKind::Line;
    let (width, height, margin) = shape_bitmap_geometry(params)?;

    let stroke_enabled = if is_line { true } else { params.stroke.enabled };
    let stroke_width = if stroke_enabled {
        let default = if is_line { 2.0 } else { MIN_STROKE_WIDTH };
        let requested = if params.stroke.width == 0.0 {
            default
        } else {
            params.stroke.width
        };
        requested.max(MIN_STROKE_WIDTH)
    } else {
        0.0
    };

    let stroke_color =
        if is_line && !params.stroke.enabled && params.fill.kind == ShapeFillKind::Solid {
            parse_hex_color(&params.fill.color).ok_or(ShapeError::InvalidColor)?
        } else {
            parse_hex_color(&params.stroke.color).ok_or(ShapeError::InvalidColor)?
        };

    let fill_color = if is_line {
        if params.arrow_head {
            if params.fill.kind == ShapeFillKind::Solid {
                Some(parse_hex_color(&params.fill.color).ok_or(ShapeError::InvalidColor)?)
            } else {
                Some(stroke_color)
            }
        } else {
            None
        }
    } else if params.fill.kind == ShapeFillKind::Solid {
        Some(parse_hex_color(&params.fill.color).ok_or(ShapeError::InvalidColor)?)
    } else {
        None
    };

    let path = build_path(params, params.width, params.height, stroke_width)
        .ok_or(ShapeError::EmptyPath)?;
    // The captured goldens use analytic coverage AA. tiny-skia's direct AA
    // differs by up to ~100 alpha units on 1px strokes; a small 4x box
    // supersample brings the coverage closer without changing the geometry.
    // Large shapes skip it.
    let supersample: u32 = if (width as u64) * (height as u64) <= 65_536 {
        4
    } else {
        1
    };
    let render_width = width * supersample;
    let render_height = height * supersample;
    let mut pixmap = Pixmap::new(render_width, render_height).ok_or(ShapeError::Allocation)?;
    let scale = supersample as f32;
    let transform = Transform::from_scale(scale, scale)
        .post_translate(margin as f32 * scale, margin as f32 * scale);

    // Lines paint through the stroke, so only closed shapes take a gradient
    // fill. Solid fills keep the exact paint path the captured goldens use.
    let gradient_paint = if !is_line && params.fill.kind == ShapeFillKind::Gradient {
        let gradient = params
            .fill
            .gradient
            .as_ref()
            .ok_or(ShapeError::InvalidGradient)?;
        Some(Paint {
            // `fill_path` applies `transform` to the shader too; keep endpoints
            // in shape space so the supersample scale lands exactly once.
            shader: gradient_shader(gradient, 1.0, 0.0)?,
            force_hq_pipeline: true,
            ..Default::default()
        })
    } else {
        None
    };

    if let Some(color) = fill_color {
        let mut paint = Paint::default();
        paint.set_color_rgba8(color[0], color[1], color[2], color[3]);
        paint.force_hq_pipeline = true;
        pixmap.fill_path(&path, &paint, FillRule::Winding, transform, None);
    } else if let Some(paint) = gradient_paint.as_ref() {
        pixmap.fill_path(&path, paint, FillRule::Winding, transform, None);
    }
    if stroke_width > 0.0 {
        let mut paint = Paint::default();
        paint.set_color_rgba8(
            stroke_color[0],
            stroke_color[1],
            stroke_color[2],
            stroke_color[3],
        );
        paint.force_hq_pipeline = true;
        // The captured goldens leave the outer 90-degree corners of a plain
        // rect uncovered; bevel is the closest tiny-skia join. Curved and
        // other shapes use the round join.
        let line_join = if params.kind == ShapeKind::Rect && params.radius <= 0.0 {
            LineJoin::Bevel
        } else {
            LineJoin::Round
        };
        let stroke = Stroke {
            width: stroke_width as f32,
            line_cap: LineCap::Round,
            line_join,
            ..Default::default()
        };
        pixmap.stroke_path(&path, &paint, &stroke, transform, None);
    }

    let pixels = downsample(&pixmap, width, height, supersample);
    Ok(RasterizedShape {
        width,
        height,
        pixels,
    })
}

fn bitmap_dimension(value: f64) -> u32 {
    value.min(MAX_SHAPE_DIM).round().max(1.0) as u32
}

fn downsample(pixmap: &Pixmap, width: u32, height: u32, factor: u32) -> Vec<u8> {
    let factor = factor as usize;
    let render_width = pixmap.width() as usize;
    let source = pixmap.pixels();
    let count = (factor * factor) as u64;
    let mut pixels = Vec::with_capacity(width as usize * height as usize * 4);
    for y in 0..height as usize {
        for x in 0..width as usize {
            let mut red = 0u64;
            let mut green = 0u64;
            let mut blue = 0u64;
            let mut alpha = 0u64;
            for row in 0..factor {
                let base = (y * factor + row) * render_width + x * factor;
                for column in 0..factor {
                    let pixel = source[base + column];
                    red += u64::from(pixel.red());
                    green += u64::from(pixel.green());
                    blue += u64::from(pixel.blue());
                    alpha += u64::from(pixel.alpha());
                }
            }
            let out_alpha = (alpha + count / 2) / count;
            if out_alpha == 0 {
                pixels.extend_from_slice(&[0, 0, 0, 0]);
            } else {
                pixels.push(((red * 255 + alpha / 2) / alpha) as u8);
                pixels.push(((green * 255 + alpha / 2) / alpha) as u8);
                pixels.push(((blue * 255 + alpha / 2) / alpha) as u8);
                pixels.push(out_alpha as u8);
            }
        }
    }
    pixels
}

pub(super) fn parse_hex_color(value: &str) -> Option<[u8; 4]> {
    let hex = value.strip_prefix('#')?;
    if !hex.is_ascii() {
        return None;
    }
    let channel = |text: &str| u8::from_str_radix(text, 16).ok();
    match hex.len() {
        3 => {
            let red = channel(&hex[0..1])?;
            let green = channel(&hex[1..2])?;
            let blue = channel(&hex[2..3])?;
            Some([red * 17, green * 17, blue * 17, 255])
        }
        4 => {
            let red = channel(&hex[0..1])?;
            let green = channel(&hex[1..2])?;
            let blue = channel(&hex[2..3])?;
            let alpha = channel(&hex[3..4])?;
            Some([red * 17, green * 17, blue * 17, alpha * 17])
        }
        6 => Some([
            channel(&hex[0..2])?,
            channel(&hex[2..4])?,
            channel(&hex[4..6])?,
            255,
        ]),
        8 => Some([
            channel(&hex[0..2])?,
            channel(&hex[2..4])?,
            channel(&hex[4..6])?,
            channel(&hex[6..8])?,
        ]),
        _ => None,
    }
}

fn build_path(params: &ShapeParams, width: f64, height: f64, stroke_width: f64) -> Option<Path> {
    let mut builder = PathBuilder::new();
    let w = width as f32;
    let h = height as f32;
    match params.kind {
        ShapeKind::Rect => {
            let radius = params.radius.max(0.0).min(width.min(height) / 2.0) as f32;
            if radius > 0.0 {
                push_rounded_rect(&mut builder, w, h, radius);
            } else {
                builder.push_rect(Rect::from_xywh(0.0, 0.0, w, h)?);
            }
        }
        ShapeKind::Ellipse => {
            builder.push_oval(Rect::from_xywh(0.0, 0.0, w, h)?);
        }
        ShapeKind::Triangle => {
            builder.move_to(w / 2.0, 0.0);
            builder.line_to(w, h);
            builder.line_to(0.0, h);
            builder.close();
        }
        ShapeKind::Star => {
            let radius_x = width * 0.525_731;
            let radius_y = height * 0.552_786;
            let center_x = width / 2.0;
            let center_y = radius_y;
            let inner_ratio = 0.382;
            for index in 0..10 {
                let scale = if index % 2 == 0 { 1.0 } else { inner_ratio };
                let angle = (index as f64) * PI / 5.0 - PI / 2.0;
                let x = center_x + radius_x * scale * angle.cos();
                let y = center_y + radius_y * scale * angle.sin();
                if index == 0 {
                    builder.move_to(x as f32, y as f32);
                } else {
                    builder.line_to(x as f32, y as f32);
                }
            }
            builder.close();
        }
        ShapeKind::BlockArrow => {
            let head_width = width * 0.4;
            let stem_top = height * 0.25;
            let stem_bottom = height * 0.75;
            builder.move_to(0.0, stem_top as f32);
            builder.line_to((width - head_width) as f32, stem_top as f32);
            builder.line_to((width - head_width) as f32, 0.0);
            builder.line_to(w, h / 2.0);
            builder.line_to((width - head_width) as f32, h);
            builder.line_to((width - head_width) as f32, stem_bottom as f32);
            builder.line_to(0.0, stem_bottom as f32);
            builder.close();
        }
        ShapeKind::Heart => {
            builder.move_to((width * 0.5) as f32, (height * 0.28) as f32);
            builder.cubic_to(
                (width * 0.32) as f32,
                (height * 0.02) as f32,
                0.0,
                (height * 0.12) as f32,
                0.0,
                (height * 0.4) as f32,
            );
            builder.cubic_to(
                0.0,
                (height * 0.65) as f32,
                (width * 0.28) as f32,
                (height * 0.82) as f32,
                (width * 0.5) as f32,
                h,
            );
            builder.cubic_to(
                (width * 0.72) as f32,
                (height * 0.82) as f32,
                w,
                (height * 0.65) as f32,
                w,
                (height * 0.4) as f32,
            );
            builder.cubic_to(
                w,
                (height * 0.12) as f32,
                (width * 0.68) as f32,
                (height * 0.02) as f32,
                (width * 0.5) as f32,
                (height * 0.28) as f32,
            );
            builder.close();
        }
        ShapeKind::Diamond => {
            builder.move_to(w / 2.0, 0.0);
            builder.line_to(w, h / 2.0);
            builder.line_to(w / 2.0, h);
            builder.line_to(0.0, h / 2.0);
            builder.close();
        }
        ShapeKind::SpeechBubble => {
            let body_height = height * 0.8;
            let radius = 12.0_f64.min(body_height / 4.0);
            builder.move_to(radius as f32, 0.0);
            builder.line_to((width - radius) as f32, 0.0);
            builder.quad_to(w, 0.0, w, radius as f32);
            builder.line_to(w, (body_height - radius) as f32);
            builder.quad_to(
                w,
                body_height as f32,
                (width - radius) as f32,
                body_height as f32,
            );
            builder.line_to((width * 0.35) as f32, body_height as f32);
            builder.line_to((width * 0.1) as f32, h);
            builder.line_to((width * 0.2) as f32, body_height as f32);
            builder.line_to(radius as f32, body_height as f32);
            builder.quad_to(0.0, body_height as f32, 0.0, (body_height - radius) as f32);
            builder.line_to(0.0, radius as f32);
            builder.quad_to(0.0, 0.0, radius as f32, 0.0);
            builder.close();
        }
        ShapeKind::Hexagon => {
            builder.move_to((width * 0.25) as f32, 0.0);
            builder.line_to((width * 0.75) as f32, 0.0);
            builder.line_to(w, h / 2.0);
            builder.line_to((width * 0.75) as f32, h);
            builder.line_to((width * 0.25) as f32, h);
            builder.line_to(0.0, h / 2.0);
            builder.close();
        }
        ShapeKind::Line => {
            builder.move_to(0.0, 0.0);
            builder.line_to(w, h);
            if params.arrow_head {
                let angle = height.atan2(width);
                let spread = PI / 6.0;
                let head_length = 12.0_f64.max(stroke_width * 4.0);
                builder.move_to(w, h);
                builder.line_to(
                    (width - head_length * (angle - spread).cos()) as f32,
                    (height - head_length * (angle - spread).sin()) as f32,
                );
                builder.line_to(
                    (width - head_length * (angle + spread).cos()) as f32,
                    (height - head_length * (angle + spread).sin()) as f32,
                );
                builder.close();
            }
        }
    }
    builder.finish()
}

fn push_rounded_rect(builder: &mut PathBuilder, width: f32, height: f32, radius: f32) {
    let radius = radius.min(width.min(height) / 2.0);
    let kappa = 0.552_284_8 * radius;
    builder.move_to(radius, 0.0);
    builder.line_to(width - radius, 0.0);
    builder.cubic_to(
        width - radius + kappa,
        0.0,
        width,
        radius - kappa,
        width,
        radius,
    );
    builder.line_to(width, height - radius);
    builder.cubic_to(
        width,
        height - radius + kappa,
        width - radius + kappa,
        height,
        width - radius,
        height,
    );
    builder.line_to(radius, height);
    builder.cubic_to(
        radius - kappa,
        height,
        0.0,
        height - radius + kappa,
        0.0,
        height - radius,
    );
    builder.line_to(0.0, radius);
    builder.cubic_to(0.0, radius - kappa, radius - kappa, 0.0, radius, 0.0);
    builder.close();
}

#[cfg(test)]
mod tests {
    use super::*;
    use photrez_document::layer_params::{
        ShapeFill, ShapeGradient, ShapeGradientKind, ShapeGradientStop, ShapeStroke,
    };

    fn params(kind: ShapeKind, width: f64, height: f64) -> ShapeParams {
        ShapeParams {
            kind,
            width,
            height,
            radius: 0.0,
            fill: ShapeFill {
                gradient: None,
                kind: ShapeFillKind::Solid,
                color: "#ff0000".to_owned(),
            },
            stroke: ShapeStroke {
                enabled: false,
                color: "#000000".to_owned(),
                width: 1.0,
            },
            arrow_head: false,
        }
    }

    fn gradient_params(kind: ShapeGradientKind) -> ShapeParams {
        let mut shape = params(ShapeKind::Rect, 8.0, 8.0);
        shape.fill.kind = ShapeFillKind::Gradient;
        shape.fill.gradient = Some(ShapeGradient {
            kind,
            start: [0.0, 0.0],
            end: [8.0, 8.0],
            radius: 4.0,
            stops: vec![
                ShapeGradientStop {
                    position: 0.0,
                    color: "#ff0000".to_owned(),
                },
                ShapeGradientStop {
                    position: 1.0,
                    color: "#0000ff".to_owned(),
                },
            ],
        });
        shape
    }

    /// A gradient fill must paint pixels and differ from both a solid fill and
    /// the other gradient kind.
    #[test]
    fn gradient_fill_paints_and_changes_the_raster() {
        let solid = rasterize_shape(&params(ShapeKind::Rect, 8.0, 8.0)).expect("solid rasterizes");
        let linear = rasterize_shape(&gradient_params(ShapeGradientKind::Linear))
            .expect("linear gradient rasterizes");
        let radial = rasterize_shape(&gradient_params(ShapeGradientKind::Radial))
            .expect("radial gradient rasterizes");
        for (name, result) in [("linear", &linear), ("radial", &radial)] {
            assert!(
                result
                    .pixels
                    .iter()
                    .skip(3)
                    .step_by(4)
                    .any(|&alpha| alpha > 0),
                "{name} gradient paints no pixels"
            );
            assert_ne!(result.pixels, solid.pixels, "{name} matches a solid fill");
        }
        assert_ne!(linear.pixels, radial.pixels, "both gradients match");
    }

    /// Endpoints stay in shape space, so `fill_path` applies the supersample
    /// transform once and an 8x8 red -> blue gradient reaches blue at the far
    /// corner.
    #[test]
    fn gradient_linear_reaches_its_last_stop_at_the_far_corner() {
        let result = rasterize_shape(&gradient_params(ShapeGradientKind::Linear))
            .expect("linear gradient rasterizes");
        let width = result.width as usize;
        let height = result.height as usize;
        let offset = ((height - 1) * width + (width - 1)) * 4;
        let corner = &result.pixels[offset..offset + 4];
        assert!(
            corner[2] > corner[0],
            "far corner {corner:?} is not blue-dominant"
        );
    }

    /// The radial geometry covers every pixel of the filled shape, so opaque
    /// stops with Pad spread leave no transparent pixels.
    #[test]
    fn radial_gradient_colors_every_covered_pixel() {
        let result = rasterize_shape(&gradient_params(ShapeGradientKind::Radial))
            .expect("radial gradient rasterizes");
        assert_eq!((result.width, result.height), (8, 8));
        for (index, alpha) in result.pixels.iter().skip(3).step_by(4).enumerate() {
            assert_eq!(
                *alpha, 255,
                "pixel {index} is not fully covered by the radial fill"
            );
        }
    }

    /// Invalid gradient definitions are refused instead of silently painting
    /// nothing.
    #[test]
    fn gradient_fill_refuses_invalid_definitions() {
        let base = gradient_params(ShapeGradientKind::Linear);
        let mut no_stops = base.clone();
        no_stops
            .fill
            .gradient
            .as_mut()
            .expect("gradient exists")
            .stops
            .clear();
        assert!(matches!(
            rasterize_shape(&no_stops),
            Err(ShapeError::InvalidGradient)
        ));

        let mut bad_position = base.clone();
        bad_position
            .fill
            .gradient
            .as_mut()
            .expect("gradient exists")
            .stops[1]
            .position = 1.5;
        assert!(matches!(
            rasterize_shape(&bad_position),
            Err(ShapeError::InvalidGradient)
        ));

        let mut bad_color = base.clone();
        bad_color
            .fill
            .gradient
            .as_mut()
            .expect("gradient exists")
            .stops[0]
            .color = "red".to_owned();
        assert!(matches!(
            rasterize_shape(&bad_color),
            Err(ShapeError::InvalidGradient)
        ));

        let mut radial = gradient_params(ShapeGradientKind::Radial);
        radial
            .fill
            .gradient
            .as_mut()
            .expect("gradient exists")
            .radius = 0.0;
        assert!(matches!(
            rasterize_shape(&radial),
            Err(ShapeError::InvalidGradient)
        ));
    }

    #[test]
    fn gradient_bitmap_fills_the_requested_size() {
        let gradient = gradient_params(ShapeGradientKind::Linear)
            .fill
            .gradient
            .expect("gradient exists");
        let bitmap = rasterize_gradient(16.0, 8.0, &gradient).expect("gradient bitmap");
        assert_eq!((bitmap.width, bitmap.height), (16, 8));
        assert_eq!(bitmap.pixels.len(), 16 * 8 * 4);
        assert!(
            bitmap
                .pixels
                .iter()
                .skip(3)
                .step_by(4)
                .any(|&alpha| alpha > 0),
            "the gradient bitmap has no coverage"
        );
        assert_eq!(
            rasterize_gradient(0.0, 8.0, &gradient).unwrap_err(),
            ShapeError::InvalidDimensions
        );
    }

    #[test]
    fn gradient_rasterization_is_deterministic() {
        for kind in [ShapeGradientKind::Linear, ShapeGradientKind::Radial] {
            let first = rasterize_shape(&gradient_params(kind.clone())).expect("first rasterizes");
            let second = rasterize_shape(&gradient_params(kind)).expect("second rasterizes");
            assert_eq!(
                first.pixels, second.pixels,
                "gradient changed between calls"
            );
        }
    }

    /// Pixel-exact on Windows, where the committed gradient PNGs were
    /// captured. Other platforms keep the structural checks and the tolerated
    /// golden comparison below, because shader coverage differs with the
    /// platform float path.
    #[cfg(windows)]
    const GRADIENT_GOLDENS: &[(&str, &[u8])] = &[
        (
            "gradient_linear",
            include_bytes!("../tests/goldens/shape/gradient_linear.png"),
        ),
        (
            "gradient_radial",
            include_bytes!("../tests/goldens/shape/gradient_radial.png"),
        ),
    ];

    #[cfg(windows)]
    #[test]
    fn gradient_goldens_match_exactly_on_windows() {
        if std::env::var("PHOTREZ_UPDATE_GOLDENS").as_deref() == Ok("1") {
            for (name, kind) in [
                ("gradient_linear", ShapeGradientKind::Linear),
                ("gradient_radial", ShapeGradientKind::Radial),
            ] {
                let result = rasterize_shape(&gradient_params(kind)).expect("gradient rasterizes");
                let path = format!(
                    "{}/tests/goldens/shape/{name}.png",
                    env!("CARGO_MANIFEST_DIR")
                );
                let image = image::RgbaImage::from_raw(result.width, result.height, result.pixels)
                    .unwrap_or_else(|| panic!("{name}: pixel buffer matches its dimensions"));
                image
                    .save(&path)
                    .unwrap_or_else(|error| panic!("{path} writes: {error}"));
            }
            return;
        }
        for (name, png) in GRADIENT_GOLDENS {
            let golden = image::load_from_memory(png)
                .unwrap_or_else(|error| panic!("{name}.png decodes: {error}"))
                .to_rgba8();
            let result = rasterize_shape(&golden_params(name)).expect("gradient rasterizes");
            assert_eq!(
                (result.width, result.height),
                golden.dimensions(),
                "{name} dimensions"
            );
            assert_eq!(result.pixels.as_slice(), golden.as_raw(), "{name} pixels");
        }
    }

    const SHAPE_GOLDENS: &[(&str, &[u8])] = &[
        (
            "triangle",
            include_bytes!("../tests/goldens/shape/triangle.png"),
        ),
        ("star", include_bytes!("../tests/goldens/shape/star.png")),
        (
            "block_arrow",
            include_bytes!("../tests/goldens/shape/block_arrow.png"),
        ),
        ("heart", include_bytes!("../tests/goldens/shape/heart.png")),
        (
            "diamond",
            include_bytes!("../tests/goldens/shape/diamond.png"),
        ),
        (
            "speech_bubble",
            include_bytes!("../tests/goldens/shape/speech_bubble.png"),
        ),
        (
            "hexagon",
            include_bytes!("../tests/goldens/shape/hexagon.png"),
        ),
        (
            "rect_rounded",
            include_bytes!("../tests/goldens/shape/rect_rounded.png"),
        ),
        ("line", include_bytes!("../tests/goldens/shape/line.png")),
        ("arrow", include_bytes!("../tests/goldens/shape/arrow.png")),
        (
            "gradient_linear",
            include_bytes!("../tests/goldens/shape/gradient_linear.png"),
        ),
        (
            "gradient_radial",
            include_bytes!("../tests/goldens/shape/gradient_radial.png"),
        ),
    ];

    fn golden_params(name: &str) -> ShapeParams {
        match name {
            "triangle" => params(ShapeKind::Triangle, 6.0, 6.0),
            "star" => params(ShapeKind::Star, 6.0, 6.0),
            "block_arrow" => params(ShapeKind::BlockArrow, 6.0, 6.0),
            "heart" => params(ShapeKind::Heart, 6.0, 6.0),
            "diamond" => params(ShapeKind::Diamond, 6.0, 6.0),
            "speech_bubble" => params(ShapeKind::SpeechBubble, 6.0, 6.0),
            "hexagon" => params(ShapeKind::Hexagon, 6.0, 6.0),
            "rect_rounded" => {
                let mut shape = params(ShapeKind::Rect, 6.0, 6.0);
                shape.radius = 1.0;
                shape
            }
            "line" => {
                let mut shape = params(ShapeKind::Line, 4.0, 4.0);
                shape.fill.kind = ShapeFillKind::None;
                shape.stroke = ShapeStroke {
                    enabled: true,
                    color: "#000000".to_owned(),
                    width: 1.0,
                };
                shape
            }
            "arrow" => {
                let mut shape = golden_params("line");
                shape.arrow_head = true;
                shape
            }
            "gradient_linear" => gradient_params(ShapeGradientKind::Linear),
            "gradient_radial" => gradient_params(ShapeGradientKind::Radial),
            _ => unreachable!("unknown shape golden {name}"),
        }
    }

    fn shape_tolerance(name: &str) -> u8 {
        // Measured premultiplied maxima against the captured compositor
        // goldens. These are AA/stroke differences, not geometry drift; the
        // line is the largest because its 1px diagonal stroke lands on
        // subpixel boundaries.
        match name {
            "triangle" | "hexagon" => 1,
            "rect_rounded" => 7,
            "diamond" => 8,
            "block_arrow" => 10,
            "star" => 17,
            "heart" => 18,
            "speech_bubble" => 26,
            "arrow" => 38,
            "line" => 66,
            "gradient_linear" | "gradient_radial" => 8,
            _ => 0,
        }
    }

    #[test]
    fn remaining_shape_goldens_match_their_pinned_frames_within_shape_tolerance() {
        let updating = std::env::var("PHOTREZ_UPDATE_GOLDENS").as_deref() == Ok("1");
        for (name, png) in SHAPE_GOLDENS {
            // In update mode the gradient files may have just been rewritten,
            // and `include_bytes!` is a compile-time snapshot: compare the file
            // on disk instead so the entry is still checked whether or not the
            // writer ran.
            let disk;
            let png: &[u8] = if updating && matches!(*name, "gradient_linear" | "gradient_radial") {
                disk = std::fs::read(format!(
                    "{}/tests/goldens/shape/{name}.png",
                    env!("CARGO_MANIFEST_DIR")
                ))
                .unwrap_or_else(|error| panic!("{name}.png reads: {error}"));
                &disk
            } else {
                png
            };
            let golden = image::load_from_memory(png)
                .unwrap_or_else(|error| panic!("{name}.png decodes: {error}"))
                .to_rgba8();
            let (golden_width, golden_height) = golden.dimensions();
            let result = rasterize_shape(&golden_params(name)).expect("shape rasterizes");
            assert_eq!(
                (result.width, result.height),
                (golden_width, golden_height),
                "{name} dimensions"
            );
            // Compare premultiplied RGB: transparent pixels have arbitrary RGB,
            // so a straight-channel comparison would report a false 255 at
            // alpha 0/1 boundaries.
            let mut max_delta = 0u8;
            for (actual, expected) in result
                .pixels
                .as_chunks::<4>()
                .0
                .iter()
                .zip(golden.as_raw().as_chunks::<4>().0.iter())
            {
                max_delta = max_delta.max(actual[3].abs_diff(expected[3]));
                for channel in 0..3 {
                    let actual_premul = u16::from(actual[channel]) * u16::from(actual[3]) / 255;
                    let expected_premul =
                        u16::from(expected[channel]) * u16::from(expected[3]) / 255;
                    max_delta = max_delta.max(actual_premul.abs_diff(expected_premul) as u8);
                }
            }
            let tolerance = shape_tolerance(name);
            assert!(
                max_delta <= tolerance,
                "{name}: premultiplied delta {max_delta} exceeds {tolerance}"
            );
        }
    }

    const RECT_STROKE_GOLDEN: [u8; 144] = [
        0, 0, 0, 0, 0, 0, 0, 127, 0, 0, 0, 127, 0, 0, 0, 127, 0, 0, 0, 127, 0, 0, 0, 0, //
        0, 0, 0, 127, 63, 0, 0, 255, 127, 0, 0, 255, 127, 0, 0, 255, 63, 0, 0, 255, 0, 0, 0,
        128, //
        0, 0, 0, 127, 127, 0, 0, 255, 255, 0, 0, 255, 255, 0, 0, 255, 128, 0, 0, 255, 0, 0, 0,
        128, //
        0, 0, 0, 127, 127, 0, 0, 255, 255, 0, 0, 255, 255, 0, 0, 255, 128, 0, 0, 255, 0, 0, 0,
        128, //
        0, 0, 0, 127, 64, 0, 0, 255, 128, 0, 0, 255, 128, 0, 0, 255, 64, 0, 0, 255, 0, 0, 0,
        128, //
        0, 0, 0, 0, 0, 0, 0, 128, 0, 0, 0, 128, 0, 0, 0, 128, 0, 0, 0, 128, 0, 0, 0, 0,
    ];
    const ELLIPSE_FILL_GOLDEN: [u8; 64] = [
        255, 0, 0, 86, 255, 0, 0, 216, 255, 0, 0, 216, 255, 0, 0, 86, //
        255, 0, 0, 216, 255, 0, 0, 255, 255, 0, 0, 255, 255, 0, 0, 216, //
        255, 0, 0, 216, 255, 0, 0, 255, 255, 0, 0, 255, 255, 0, 0, 216, //
        255, 0, 0, 86, 255, 0, 0, 216, 255, 0, 0, 216, 255, 0, 0, 86,
    ];

    #[test]
    fn shape_goldens_match_their_pinned_frames_within_documented_tolerance() {
        let mut rect = params(ShapeKind::Rect, 4.0, 4.0);
        rect.stroke = ShapeStroke {
            enabled: true,
            color: "#000000".to_owned(),
            width: 1.0,
        };
        let stroked = rasterize_shape(&rect).expect("stroked rect rasterizes");
        assert_eq!((stroked.width, stroked.height), (6, 6));
        // The captured golden leaves the four outer bevel corners uncovered,
        // while tiny-skia paints part of them. The measured bound is 36; every
        // other channel is within one unit.
        for (index, (actual, expected)) in stroked
            .pixels
            .as_chunks::<4>()
            .0
            .iter()
            .zip(RECT_STROKE_GOLDEN.as_chunks::<4>().0.iter())
            .enumerate()
        {
            let tolerance = if matches!(index, 0 | 5 | 30 | 35) {
                36
            } else {
                1
            };
            for (actual, expected) in actual.iter().zip(expected.iter()) {
                assert!(
                    actual.abs_diff(*expected) <= tolerance,
                    "rect pixel {index}: got {actual:?}, expected {expected:?}"
                );
            }
        }

        let ellipse =
            rasterize_shape(&params(ShapeKind::Ellipse, 4.0, 4.0)).expect("ellipse rasterizes");
        assert_eq!((ellipse.width, ellipse.height), (4, 4));
        // The 2x2 centre is exact; the anti-aliased rim differs by up to 13
        // alpha units between the captured ellipse path and tiny-skia.
        for (index, (actual, expected)) in ellipse
            .pixels
            .as_chunks::<4>()
            .0
            .iter()
            .zip(ELLIPSE_FILL_GOLDEN.as_chunks::<4>().0.iter())
            .enumerate()
        {
            let tolerance = if matches!(index, 5 | 6 | 9 | 10) {
                0
            } else {
                13
            };
            for (actual, expected) in actual.iter().zip(expected.iter()) {
                assert!(
                    actual.abs_diff(*expected) <= tolerance,
                    "ellipse pixel {index}: got {actual:?}, expected {expected:?}"
                );
            }
        }
    }

    #[test]
    fn filled_rect_is_opaque_red() {
        let shape = rasterize_shape(&params(ShapeKind::Rect, 4.0, 4.0)).expect("rect rasterizes");
        assert_eq!((shape.width, shape.height), (4, 4));
        for pixel in shape.pixels.as_chunks::<4>().0 {
            assert_eq!(*pixel, [255, 0, 0, 255]);
        }
    }

    #[test]
    fn display_scale_rasterization_shrinks_proportionally() {
        let mut full_params = params(ShapeKind::Rect, 200.0, 100.0);
        full_params.stroke = ShapeStroke {
            enabled: true,
            color: "#000000".to_owned(),
            width: 8.0,
        };
        let full = rasterize_shape(&full_params).expect("full rasterizes");
        let half = rasterize_shape_scaled(&full_params, 0.5).expect("half rasterizes");
        assert!(
            (half.width as i64 - full.width as i64 / 2).abs() <= 2,
            "half width {} vs full {}",
            half.width,
            full.width
        );
        assert!(
            (half.height as i64 - full.height as i64 / 2).abs() <= 2,
            "half height {} vs full {}",
            half.height,
            full.height
        );
        assert_eq!(
            rasterize_shape_scaled(&full_params, 1.0).expect("one"),
            full,
            "scale 1 is the exact bitmap"
        );
    }

    #[test]
    fn stroke_margin_expands_the_bitmap() {
        let mut params = params(ShapeKind::Rect, 4.0, 4.0);
        params.stroke = ShapeStroke {
            enabled: true,
            color: "#000000".to_owned(),
            width: 1.0,
        };
        let shape = rasterize_shape(&params).expect("stroked rect rasterizes");
        assert_eq!(shape_render_margin(&params), 1.0);
        assert_eq!((shape.width, shape.height), (6, 6));
    }

    #[test]
    fn bitmap_dimensions_match_rasterization_and_cap_without_allocating() {
        let mut shape_params = params(ShapeKind::Rect, 4.25, 6.5);
        shape_params.stroke = ShapeStroke {
            enabled: true,
            color: "#000000".to_owned(),
            width: 1.25,
        };
        assert_eq!(shape_bitmap_dimensions(&shape_params), Ok((7, 9)));
        let rasterized = rasterize_shape(&shape_params).expect("small shape rasterizes");
        assert_eq!((rasterized.width, rasterized.height), (7, 9));

        let oversized = params(ShapeKind::Rect, MAX_SHAPE_DIM + 1.0, 3.0);
        assert_eq!(
            shape_bitmap_dimensions(&oversized),
            Ok((MAX_SHAPE_DIM as u32, 3))
        );
    }

    #[test]
    fn invalid_dimensions_and_colors_are_rejected() {
        assert_eq!(
            rasterize_shape(&params(ShapeKind::Rect, 0.0, 4.0)).unwrap_err(),
            ShapeError::InvalidDimensions
        );
        let mut invalid_color = params(ShapeKind::Rect, 4.0, 4.0);
        invalid_color.fill.color = "not-a-color".to_owned();
        assert_eq!(
            rasterize_shape(&invalid_color).unwrap_err(),
            ShapeError::InvalidColor
        );
    }

    #[test]
    fn hex_colors_accept_short_and_alpha_forms() {
        assert_eq!(parse_hex_color("#f00"), Some([255, 0, 0, 255]));
        assert_eq!(parse_hex_color("#0f08"), Some([0, 255, 0, 136]));
        assert_eq!(parse_hex_color("#11223344"), Some([17, 34, 51, 68]));
        assert_eq!(parse_hex_color("112233"), None);
    }
}
