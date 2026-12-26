use super::*;

pub(super) fn painted_smart_guides(
    window: &mut gpui_kit::Window,
    cx: &mut gpui_kit::App,
    bounds: Bounds<Pixels>,
    page: (f32, f32, f32, f32),
    doc: (f32, f32),
    guides: &[SmartGuide],
) {
    if guides.is_empty() {
        return;
    }
    let (page_x, page_y, page_w, page_h) = page;
    let (doc_w, doc_h) = doc;
    let mut guide_mask = window.content_mask();
    guide_mask.bounds = bounds;
    window.with_content_mask(Some(guide_mask), |window| {
        for guide in guides {
            let color = match guide.kind {
                SmartGuideKind::Canvas => gpui_kit::rgba(0x00C3_FFE6).into(),
                SmartGuideKind::Layer => gpui_kit::rgba(0xE031_83E6).into(),
                SmartGuideKind::Gap => gpui_kit::rgba(0xF59E_0BE6).into(),
            };
            let Some(from) = doc_point_to_window(
                page_x,
                page_y,
                page_w,
                page_h,
                doc_w,
                doc_h,
                [guide.x1, guide.y1],
            ) else {
                continue;
            };
            let Some(to) = doc_point_to_window(
                page_x,
                page_y,
                page_w,
                page_h,
                doc_w,
                doc_h,
                [guide.x2, guide.y2],
            ) else {
                continue;
            };
            let start = (f32::from(from.x), f32::from(from.y));
            let end = (f32::from(to.x), f32::from(to.y));
            if guide.is_dashed {
                painted_dashed_line(window, start, end, 1.5, 4.0, 2.0, bounds, color);
            } else if let Some(clipped) =
                clip_line_to_rect(start, end, expanded_clip_rect(bounds, 2.0))
            {
                let mut path = PathBuilder::stroke(px(1.5));
                path.move_to(point(px(clipped.from.0), px(clipped.from.1)));
                path.line_to(point(px(clipped.to.0), px(clipped.to.1)));
                if let Ok(path) = path.build() {
                    window.paint_path(path, color);
                }
            }
            if guide.kind == SmartGuideKind::Gap {
                let mut caps = PathBuilder::stroke(px(1.5));
                if guide.is_horizontal() {
                    caps.move_to(point(px(start.0), px(start.1 - 4.0)));
                    caps.line_to(point(px(start.0), px(start.1 + 4.0)));
                    caps.move_to(point(px(end.0), px(end.1 - 4.0)));
                    caps.line_to(point(px(end.0), px(end.1 + 4.0)));
                } else if guide.is_vertical() {
                    caps.move_to(point(px(start.0 - 4.0), px(start.1)));
                    caps.line_to(point(px(start.0 + 4.0), px(start.1)));
                    caps.move_to(point(px(end.0 - 4.0), px(end.1)));
                    caps.line_to(point(px(end.0 + 4.0), px(end.1)));
                }
                if let Ok(path) = caps.build() {
                    window.paint_path(path, color);
                }
                if let Some(label) = &guide.label {
                    let mid_x = (start.0 + end.0) * 0.5;
                    let mid_y = (start.1 + end.1) * 0.5;
                    let badge_w = (label.len() as f32 * 7.0 + 10.0).max(32.0);
                    let badge_h = 16.0;
                    let badge_bounds = Bounds {
                        origin: point(px(mid_x - badge_w * 0.5), px(mid_y - badge_h * 0.5)),
                        size: size(px(badge_w), px(badge_h)),
                    };
                    window.paint_quad(gpui_kit::quad(
                        badge_bounds,
                        Corners::all(px(3.0)),
                        gpui_kit::rgba(0x1B1D_22FF),
                        gpui_kit::Edges::all(px(1.0)),
                        color,
                        BorderStyle::Solid,
                    ));
                    let font = gpui_kit::Font {
                        weight: gpui_kit::FontWeight::BOLD,
                        ..window.text_style().font()
                    };
                    let run = gpui_kit::TextRun {
                        len: label.len(),
                        font,
                        color,
                        background_color: None,
                        underline: None,
                        strikethrough: None,
                    };
                    let shaped = window.text_system().shape_line(
                        label.clone().into(),
                        px(10.0),
                        &[run],
                        None,
                    );
                    let text_w = f32::from(shaped.width);
                    let line_h = px(13.0);
                    let text_origin = point(px(mid_x - text_w * 0.5), px(mid_y - 6.5));
                    let _ = shaped.paint(
                        text_origin,
                        line_h,
                        gpui_kit::TextAlign::Left,
                        None,
                        window,
                        cx,
                    );
                }
            }
        }
    });
}

pub(super) fn painted_circle(
    window: &mut gpui_kit::Window,
    center: (f32, f32),
    radius: f32,
    stroke: Option<f32>,
    color: gpui_kit::Hsla,
) {
    let mut path = match stroke {
        Some(width) => PathBuilder::stroke(px(width)),
        None => PathBuilder::fill(),
    };
    for step in 0..=48 {
        let t = step as f32 / 48.0 * std::f32::consts::TAU;
        let (sin, cos) = t.sin_cos();
        let p = point(px(center.0 + radius * cos), px(center.1 + radius * sin));
        if step == 0 {
            path.move_to(p);
        } else {
            path.line_to(p);
        }
    }
    path.close();
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}

/// The rotate-cursor sprite: the 32-unit glyph scaled to the OS cursor size,
/// its (1, 7) hotspot anchored at the pointer, white fill with a black
/// 1.2-unit stroke, rotated with the pointer angle.
pub(super) fn painted_rotate_cursor(
    window: &mut gpui_kit::Window,
    position: (f32, f32),
    angle: f32,
) {
    let scale: f32 = crate::app::cursor::painted_cursor_size() / 32.0;
    let polygon = crate::app::transform_geometry::rotate_cursor_polygon(f64::from(angle));
    let mut fill = PathBuilder::fill();
    let mut stroke = PathBuilder::stroke(px(1.2 * scale));
    for (index, (x, y)) in polygon.iter().enumerate() {
        let p = point(
            px(position.0 - 1.0 * scale + *x * scale),
            px(position.1 - 7.0 * scale + *y * scale),
        );
        if index == 0 {
            fill.move_to(p);
            stroke.move_to(p);
        } else {
            fill.line_to(p);
            stroke.line_to(p);
        }
    }
    fill.close();
    stroke.close();
    if let Ok(path) = fill.build() {
        window.paint_path(path, hsla(0., 0., 1., 1.));
    }
    if let Ok(path) = stroke.build() {
        window.paint_path(path, hsla(0., 0., 0., 1.));
    }
}

/// The artboard edge around the page: a 1px white-at-10% border on the page
/// rect and a 1px black-at-60% ring one pixel outside it.
///
/// A third chrome layer, an 8px offset with a 32px blur, is not painted:
/// this path has no blur primitive, so the deviation ships with the measurement.
pub(super) fn painted_artboard_chrome(window: &mut gpui_kit::Window, page: Bounds<Pixels>) {
    window.paint_quad(outline(
        page.dilate(px(1.)),
        hsla(0., 0., 0., 0.6),
        BorderStyle::Solid,
    ));
    window.paint_quad(outline(page, color::WHITE_10, BorderStyle::Solid));
}

/// A white square handle with an accent rim, centred on a window point.
pub(super) fn painted_handle(window: &mut gpui_kit::Window, center: (f32, f32), edge: f32) {
    let bounds = Bounds {
        origin: point(px(center.0 - edge / 2.), px(center.1 - edge / 2.)),
        size: size(px(edge), px(edge)),
    };
    window.paint_quad(fill(bounds, hsla(0., 0., 1., 1.)));
    window.paint_quad(outline(bounds, color::ACCENT, BorderStyle::Solid));
}

/// Upper bound on emitted dashes per ellipse pass to keep high-zoom frames bounded.
const MAX_ELLIPSE_DASHES: usize = 2048;

fn expanded_clip_rect(clip: Bounds<Pixels>, pad: f32) -> (f32, f32, f32, f32) {
    let min_x = f32::from(clip.origin.x) - pad;
    let min_y = f32::from(clip.origin.y) - pad;
    let max_x = f32::from(clip.origin.x) + f32::from(clip.size.width) + pad;
    let max_y = f32::from(clip.origin.y) + f32::from(clip.size.height) + pad;
    (min_x, min_y, max_x, max_y)
}

struct ClippedSegment {
    from: (f32, f32),
    to: (f32, f32),
    start_dist: f32,
}

/// Liang-Barsky line clip returning the clipped endpoints and start distance along the original segment.
fn clip_line_to_rect(
    from: (f32, f32),
    to: (f32, f32),
    rect: (f32, f32, f32, f32),
) -> Option<ClippedSegment> {
    let (min_x, min_y, max_x, max_y) = rect;
    let dx = to.0 - from.0;
    let dy = to.1 - from.1;
    let length = (dx * dx + dy * dy).sqrt();
    if !length.is_finite() || length <= f32::EPSILON {
        return None;
    }
    let mut t0 = 0.0_f32;
    let mut t1 = 1.0_f32;
    for (p, q) in [
        (-dx, from.0 - min_x),
        (dx, max_x - from.0),
        (-dy, from.1 - min_y),
        (dy, max_y - from.1),
    ] {
        if p == 0.0 {
            if q < 0.0 {
                return None;
            }
        } else {
            let r = q / p;
            if p < 0.0 {
                if r > t1 {
                    return None;
                }
                if r > t0 {
                    t0 = r;
                }
            } else {
                if r < t0 {
                    return None;
                }
                if r < t1 {
                    t1 = r;
                }
            }
        }
    }
    if t1 <= t0 {
        return None;
    }
    Some(ClippedSegment {
        from: (from.0 + dx * t0, from.1 + dy * t0),
        to: (from.0 + dx * t1, from.1 + dy * t1),
        start_dist: t0 * length,
    })
}

#[allow(clippy::too_many_arguments)] // Coordinate-heavy rendering keeps endpoints and dash parameters explicit.
fn collect_dashed_line_segments(
    from: (f32, f32),
    to: (f32, f32),
    dash: f32,
    gap: f32,
    offset: f32,
    rect: (f32, f32, f32, f32),
) -> Vec<((f32, f32), (f32, f32))> {
    let mut out = Vec::new();
    let Some(ClippedSegment {
        from: c_from,
        to: c_to,
        start_dist,
    }) = clip_line_to_rect(from, to, rect)
    else {
        return out;
    };
    let (dx, dy) = (c_to.0 - c_from.0, c_to.1 - c_from.1);
    let length = (dx * dx + dy * dy).sqrt();
    if length <= f32::EPSILON {
        return out;
    }
    let (ux, uy) = (dx / length, dy / length);
    let period = dash + gap;
    let phase = (offset - start_dist).rem_euclid(period);
    let mut travelled = -(period - phase);
    while travelled < length {
        let start = travelled.max(0.0);
        let end = (travelled + dash).min(length);
        if end > start {
            out.push((
                (c_from.0 + ux * start, c_from.1 + uy * start),
                (c_from.0 + ux * end, c_from.1 + uy * end),
            ));
        }
        travelled += period;
    }
    out
}

#[allow(clippy::too_many_arguments)] // Coordinate-heavy rendering keeps endpoints and dash parameters explicit.
pub(super) fn painted_dashed_line(
    window: &mut gpui_kit::Window,
    from: (f32, f32),
    to: (f32, f32),
    width: f32,
    dash: f32,
    gap: f32,
    clip: Bounds<Pixels>,
    color: gpui_kit::Hsla,
) {
    painted_dashed_line_offset(window, from, to, width, dash, gap, 0.0, clip, color);
}

#[allow(clippy::too_many_arguments)] // Coordinate-heavy rendering keeps endpoints and dash parameters explicit.
fn painted_dashed_line_offset(
    window: &mut gpui_kit::Window,
    from: (f32, f32),
    to: (f32, f32),
    width: f32,
    dash: f32,
    gap: f32,
    offset: f32,
    clip: Bounds<Pixels>,
    color: gpui_kit::Hsla,
) {
    let rect = expanded_clip_rect(clip, width + 2.0);
    let segments = collect_dashed_line_segments(from, to, dash, gap, offset, rect);
    if segments.is_empty() {
        return;
    }
    let mut path = PathBuilder::stroke(px(width));
    for (a, b) in segments {
        path.move_to(point(px(a.0), px(a.1)));
        path.line_to(point(px(b.0), px(b.1)));
    }
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}

fn collect_dashed_polyline_segments(
    points: &[(f32, f32)],
    dash: f32,
    gap: f32,
    offset: f32,
    rect: (f32, f32, f32, f32),
) -> Vec<((f32, f32), (f32, f32))> {
    let mut out = Vec::new();
    if points.len() < 2 {
        return out;
    }
    let period = dash + gap;
    let mut position = -offset.rem_euclid(period);
    for pair in points.windows(2) {
        let from = (pair[0].0, pair[0].1);
        let to = (pair[1].0, pair[1].1);
        let (dx, dy) = (to.0 - from.0, to.1 - from.1);
        let length = (dx * dx + dy * dy).sqrt();
        if !length.is_finite() || length <= f32::EPSILON {
            continue;
        }
        if let Some(ClippedSegment {
            from: c_from,
            to: c_to,
            start_dist,
        }) = clip_line_to_rect(from, to, rect)
        {
            let (cdx, cdy) = (c_to.0 - c_from.0, c_to.1 - c_from.1);
            let clipped_len = (cdx * cdx + cdy * cdy).sqrt();
            if clipped_len > f32::EPSILON {
                let (ux, uy) = (cdx / clipped_len, cdy / clipped_len);
                let mut local = position - start_dist;
                if local < -period {
                    local += ((-local / period).floor()) * period;
                }
                while local < clipped_len {
                    let start = local.max(0.0);
                    let end = (local + dash).min(clipped_len);
                    if end > start {
                        out.push((
                            (c_from.0 + ux * start, c_from.1 + uy * start),
                            (c_from.0 + ux * end, c_from.1 + uy * end),
                        ));
                    }
                    local += period;
                }
            }
        }
        position -= length;
        position = position.rem_euclid(period) - period;
    }
    out
}

#[allow(clippy::too_many_arguments)] // Coordinate-heavy rendering keeps endpoints and dash parameters explicit.
pub(super) fn painted_dashed_polyline(
    window: &mut gpui_kit::Window,
    points: &[(f32, f32)],
    width: f32,
    dash: f32,
    gap: f32,
    offset: f32,
    clip: Bounds<Pixels>,
    color: gpui_kit::Hsla,
) {
    let rect = expanded_clip_rect(clip, width + 2.0);
    let segments = collect_dashed_polyline_segments(points, dash, gap, offset, rect);
    if segments.is_empty() {
        return;
    }
    let mut path = PathBuilder::stroke(px(width));
    for (a, b) in segments {
        path.move_to(point(px(a.0), px(a.1)));
        path.line_to(point(px(b.0), px(b.1)));
    }
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}

#[allow(clippy::too_many_arguments)] // Coordinate-heavy rendering keeps endpoints and dash parameters explicit.
pub(super) fn painted_dashed_circle(
    window: &mut gpui_kit::Window,
    center: (f32, f32),
    radius: f32,
    width: f32,
    dash: f32,
    gap: f32,
    clip: Bounds<Pixels>,
    color: gpui_kit::Hsla,
) {
    painted_dashed_ellipse(
        window, center, radius, radius, width, dash, gap, 0.0, clip, color,
    );
}

/// Partition `[0, TAU)` into angular intervals of the ellipse that lie inside `rect`.
fn visible_ellipse_intervals(
    center: (f32, f32),
    rx: f32,
    ry: f32,
    rect: (f32, f32, f32, f32),
) -> Vec<(f32, f32)> {
    let (min_x, min_y, max_x, max_y) = rect;
    let mut cuts = vec![0.0_f32, std::f32::consts::TAU];
    let push_pair = |cuts: &mut Vec<f32>, a: f32| {
        cuts.push(a.rem_euclid(std::f32::consts::TAU));
    };
    for x in [min_x, max_x] {
        let u = (x - center.0) / rx;
        if (-1.0..=1.0).contains(&u) {
            let theta = u.acos();
            push_pair(&mut cuts, theta);
            push_pair(&mut cuts, std::f32::consts::TAU - theta);
        }
    }
    for y in [min_y, max_y] {
        let v = (y - center.1) / ry;
        if (-1.0..=1.0).contains(&v) {
            let theta = v.asin();
            push_pair(&mut cuts, theta);
            push_pair(&mut cuts, std::f32::consts::PI - theta);
        }
    }
    cuts.sort_by(|a, b| a.total_cmp(b));
    cuts.dedup_by(|a, b| (*a - *b).abs() < 1e-6);
    let mut intervals = Vec::new();
    for pair in cuts.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        if b - a < 1e-6 {
            continue;
        }
        let mid = (a + b) * 0.5;
        let (sin, cos) = mid.sin_cos();
        let px = center.0 + rx * cos;
        let py = center.1 + ry * sin;
        if px >= min_x && px <= max_x && py >= min_y && py <= max_y {
            intervals.push((a, b));
        }
    }
    intervals
}

#[allow(clippy::too_many_arguments)] // one knob per SelectionRenderer stroke property
fn collect_dashed_ellipse_polylines(
    center: (f32, f32),
    rx: f32,
    ry: f32,
    dash: f32,
    gap: f32,
    offset: f32,
    rect: (f32, f32, f32, f32),
) -> Vec<Vec<(f32, f32)>> {
    let mut out = Vec::new();
    if rx <= f32::EPSILON || ry <= f32::EPSILON {
        return out;
    }
    let intervals = visible_ellipse_intervals(center, rx, ry, rect);
    if intervals.is_empty() {
        return out;
    }
    // Ramanujan's approximation keeps the dash period in real px.
    let perimeter = std::f32::consts::PI
        * (3.0 * (rx + ry) - ((3.0 * rx + ry) * (rx + 3.0 * ry)).sqrt()).max(1.0);
    let period = dash + gap;
    let raw_segments = (perimeter / period).ceil().max(4.0) as usize;
    let step = std::f32::consts::TAU / raw_segments as f32;
    let on = step * dash / period;
    let phase = (offset / period).rem_euclid(1.0) * step;
    let total_dashes: i64 = intervals
        .iter()
        .map(|(iv_start, iv_end)| {
            let first_idx = ((iv_start - phase - on) / step).floor() as i64;
            let last_idx = ((iv_end - phase) / step).ceil() as i64;
            (last_idx - first_idx + 1).max(0)
        })
        .sum();
    if total_dashes > MAX_ELLIPSE_DASHES as i64 {
        const FALLBACK_SUBDIVS: usize = 64;
        for (iv_start, iv_end) in intervals {
            let mut poly = Vec::with_capacity(FALLBACK_SUBDIVS + 1);
            for sub in 0..=FALLBACK_SUBDIVS {
                let t = iv_start + (iv_end - iv_start) * sub as f32 / FALLBACK_SUBDIVS as f32;
                let (sin, cos) = t.sin_cos();
                poly.push((center.0 + rx * cos, center.1 + ry * sin));
            }
            out.push(poly);
        }
        return out;
    }
    for (iv_start, iv_end) in intervals {
        let first_idx = ((iv_start - phase - on) / step).floor() as i64;
        let last_idx = ((iv_end - phase) / step).ceil() as i64;
        let mut idx = first_idx;
        while idx <= last_idx && out.len() < MAX_ELLIPSE_DASHES {
            let start = idx as f32 * step + phase;
            let end = start + on;
            let seg_start = start.max(iv_start);
            let seg_end = end.min(iv_end);
            if seg_end > seg_start {
                let mut poly = Vec::with_capacity(5);
                for sub in 0..=4 {
                    let t = seg_start + (seg_end - seg_start) * sub as f32 / 4.0;
                    let (sin, cos) = t.sin_cos();
                    poly.push((center.0 + rx * cos, center.1 + ry * sin));
                }
                out.push(poly);
            }
            idx += 1;
        }
        if out.len() >= MAX_ELLIPSE_DASHES {
            break;
        }
    }
    out
}

#[allow(clippy::too_many_arguments)] // one knob per SelectionRenderer stroke property
pub(super) fn painted_dashed_ellipse(
    window: &mut gpui_kit::Window,
    center: (f32, f32),
    rx: f32,
    ry: f32,
    width: f32,
    dash: f32,
    gap: f32,
    offset: f32,
    clip: Bounds<Pixels>,
    color: gpui_kit::Hsla,
) {
    let rect = expanded_clip_rect(clip, width + 2.0);
    let polylines = collect_dashed_ellipse_polylines(center, rx, ry, dash, gap, offset, rect);
    if polylines.is_empty() {
        return;
    }
    let mut path = PathBuilder::stroke(px(width));
    for poly in polylines {
        for (i, p) in poly.into_iter().enumerate() {
            if i == 0 {
                path.move_to(point(px(p.0), px(p.1)));
            } else {
                path.line_to(point(px(p.0), px(p.1)));
            }
        }
    }
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}

/// Point `distance` document units from `from` towards `to`.
pub(super) fn step_towards(from: [f64; 2], to: [f64; 2], distance: f64) -> [f64; 2] {
    let dx = to[0] - from[0];
    let dy = to[1] - from[1];
    let length = (dx * dx + dy * dy).sqrt();
    if length <= f64::EPSILON {
        return from;
    }
    let t = (distance / length).min(1.0);
    [from[0] + dx * t, from[1] + dy * t]
}

pub(super) fn doc_point_to_window(
    page_x: f32,
    page_y: f32,
    page_w: f32,
    page_h: f32,
    doc_w: f32,
    doc_h: f32,
    point_doc: [f64; 2],
) -> Option<Point<Pixels>> {
    if !page_w.is_finite() || !page_h.is_finite() || page_w <= 0. || page_h <= 0. {
        return None;
    }
    let x = page_x + page_w * (point_doc[0] as f32 / doc_w);
    let y = page_y + page_h * (point_doc[1] as f32 / doc_h);
    if !x.is_finite() || !y.is_finite() {
        return None;
    }
    Some(point(px(x), px(y)))
}

pub(super) fn doc_rect_to_window(
    page_x: f32,
    page_y: f32,
    page_w: f32,
    page_h: f32,
    doc_w: f32,
    doc_h: f32,
    rect: (f64, f64, f64, f64),
) -> Option<Bounds<Pixels>> {
    if !page_w.is_finite() || !page_h.is_finite() || page_w <= 0. || page_h <= 0. {
        return None;
    }
    let (x, y, width, height) = rect;
    if ![x, y, width, height].iter().all(|value| value.is_finite()) {
        return None;
    }
    let left = page_x + page_w * (x as f32 / doc_w);
    let top = page_y + page_h * (y as f32 / doc_h);
    let right = page_x + page_w * ((x + width) as f32 / doc_w);
    let bottom = page_y + page_h * ((y + height) as f32 / doc_h);
    if !left.is_finite() || !top.is_finite() || right <= left || bottom <= top {
        return None;
    }
    Some(Bounds {
        origin: point(px(left), px(top)),
        size: size(px(right - left), px(bottom - top)),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn high_zoom_16k_rect_and_ellipse_dashes_stay_bounded_to_viewport() {
        let rect = (0.0, 0.0, 1280.0, 720.0);
        let far = 16_384.0_f32 * 100.0;
        let ring = [(0.0, 0.0), (far, 0.0), (far, far), (0.0, far), (0.0, 0.0)];
        let poly = collect_dashed_polyline_segments(&ring, 4.0, 4.0, 0.0, rect);
        assert!(!poly.is_empty());
        assert!(
            poly.len() <= 512,
            "unexpected polyline dash count {}",
            poly.len()
        );

        let guide = collect_dashed_line_segments(
            (640.0, -1_000_000.0),
            (640.0, 1_000_000.0),
            4.0,
            2.0,
            0.0,
            rect,
        );
        assert!(!guide.is_empty());
        assert!(
            guide.len() <= 200,
            "unexpected guide dash count {}",
            guide.len()
        );

        let ellipse = collect_dashed_ellipse_polylines(
            (far * 0.5, far * 0.5),
            far * 0.5,
            far * 0.5,
            4.0,
            4.0,
            0.0,
            rect,
        );
        assert!(
            ellipse.len() <= MAX_ELLIPSE_DASHES,
            "unexpected ellipse dash count {}",
            ellipse.len()
        );
        let edge_ellipse = collect_dashed_ellipse_polylines(
            (640.0, far * 0.5),
            far * 0.5,
            far * 0.5,
            4.0,
            4.0,
            0.0,
            rect,
        );
        assert!(!edge_ellipse.is_empty());
        assert!(edge_ellipse.len() <= MAX_ELLIPSE_DASHES);
    }

    #[test]
    fn clipped_dashed_line_preserves_world_dash_phase() {
        let segs = collect_dashed_line_segments(
            (0.0, 50.0),
            (100.0, 50.0),
            4.0,
            2.0,
            0.0,
            (6.5, 0.0, 20.0, 100.0),
        );
        let dash_at_12 = segs.iter().find(|(a, b)| a.0 <= 12.01 && b.0 >= 15.99);
        assert!(
            dash_at_12.is_some(),
            "expected dash at 12..16, got {segs:?}"
        );
    }

    #[test]
    fn extreme_ellipse_budget_fallback_keeps_all_visible_arcs() {
        let rect = (0.0, 0.0, 1280.0, 720.0);
        let polylines = collect_dashed_ellipse_polylines(
            (-818_560.0, 360.0),
            819_200.0,
            100.0,
            4.0,
            4.0,
            0.0,
            rect,
        );
        assert!(
            polylines.len() >= 2 && polylines.len() <= MAX_ELLIPSE_DASHES,
            "expected both visible arcs within budget, got {}",
            polylines.len()
        );
        let has_upper = polylines.iter().any(|p| p.iter().any(|(_, y)| *y < 360.0));
        let has_lower = polylines.iter().any(|p| p.iter().any(|(_, y)| *y > 360.0));
        assert!(has_upper && has_lower, "missing upper or lower visible arc");
    }
}
