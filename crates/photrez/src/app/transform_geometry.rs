//! Transform geometry for the Move and Selection tools.
//!
//! All coordinates are document space unless named `screen`. Angles are
//! degrees, positive = clockwise in screen space (Y-down), the convention the
//! handles and the rotate pin are measured in.

use photrez_core::document::content::{LayerType, PtzLayer, Transform2D};
use photrez_core::document::layer_params::TextBoxMode;

pub(crate) const DEG: f64 = std::f64::consts::PI / 180.0;
pub(crate) const HANDLE_HIT_PX: f64 = 16.0;

/// Screen-pixel dead band past a handle, kept under the 24px top rotate pin.
pub(crate) const HANDLE_DEADZONE_PX: f64 = 4.0;

/// The selection frame size: shape rect, text ink (or Area box), else width/height.
pub(crate) fn layer_frame_size(layer: &PtzLayer) -> (f64, f64) {
    match layer.layer_type {
        LayerType::Shape => layer
            .shape_params
            .as_ref()
            .and_then(photrez_core::render::shape_raster_dimensions)
            .map(|(width, height)| (f64::from(width), f64::from(height)))
            .unwrap_or((layer.width, layer.height)),
        LayerType::Text => layer
            .text_data
            .as_ref()
            .map(|data| match data.box_mode {
                TextBoxMode::Area => (data.box_width.max(1.0), data.box_height.max(1.0)),
                TextBoxMode::Point => {
                    photrez_core::render::measure_text_bounds(data, Some(crate::INTER))
                        .map(|(width, height)| (f64::from(width), f64::from(height)))
                        .unwrap_or((layer.width, layer.height))
                }
            })
            .unwrap_or((layer.width, layer.height)),
        _ => (layer.width, layer.height),
    }
}

/// The position lock in force; a Background's missing per-axis lock reads as locked.
pub(crate) fn effective_lock_position(layer: &PtzLayer) -> bool {
    layer
        .lock_position
        .unwrap_or_else(|| layer.is_background.unwrap_or(false))
}

/// The rotation lock in force for a layer; see [`effective_lock_position`].
pub(crate) fn effective_lock_rotation(layer: &PtzLayer) -> bool {
    layer
        .lock_rotation
        .unwrap_or_else(|| layer.is_background.unwrap_or(false))
}

/// Whether the Move tool may transform this layer: no base lock, not both axes locked.
pub(crate) fn layer_can_transform(layer: &PtzLayer) -> bool {
    if layer.locked {
        return false;
    }
    !(effective_lock_position(layer) && effective_lock_rotation(layer))
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Point {
    pub x: f64,
    pub y: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Handle {
    Nw,
    Ne,
    Se,
    Sw,
    N,
    E,
    S,
    W,
    Move,
    Rotate,
}

impl Handle {
    pub(crate) fn contains_east(self) -> bool {
        matches!(self, Handle::Ne | Handle::Se | Handle::E)
    }
    pub(crate) fn contains_west(self) -> bool {
        matches!(self, Handle::Nw | Handle::Sw | Handle::W)
    }
    pub(crate) fn contains_north(self) -> bool {
        matches!(self, Handle::Nw | Handle::Ne | Handle::N)
    }
    pub(crate) fn contains_south(self) -> bool {
        matches!(self, Handle::Sw | Handle::Se | Handle::S)
    }
    pub(crate) fn is_corner(self) -> bool {
        matches!(self, Handle::Nw | Handle::Ne | Handle::Se | Handle::Sw)
    }
}

pub(crate) fn rotate_point(point: Point, center: Point, deg: f64) -> Point {
    let rad = deg * DEG;
    let (cos, sin) = (rad.cos(), rad.sin());
    let dx = point.x - center.x;
    let dy = point.y - center.y;
    Point {
        x: center.x + dx * cos - dy * sin,
        y: center.y + dx * sin + dy * cos,
    }
}

pub(crate) fn layer_center(transform: &Transform2D, width: f64, height: f64) -> Point {
    let effective_w = width * transform.scale_x.abs();
    let effective_h = height * transform.scale_y.abs();
    Point {
        x: transform.x + effective_w / 2.0,
        y: transform.y + effective_h / 2.0,
    }
}

/// Visual corners in TL, TR, BR, BL order. Flip mirrors the texture only, so
/// the visual rectangle ignores `flip_h`/`flip_v`.
pub(crate) fn layer_corners(transform: &Transform2D, width: f64, height: f64) -> [Point; 4] {
    let effective_w = width * transform.scale_x.abs();
    let effective_h = height * transform.scale_y.abs();
    let raw = [
        Point {
            x: transform.x,
            y: transform.y,
        },
        Point {
            x: transform.x + effective_w,
            y: transform.y,
        },
        Point {
            x: transform.x + effective_w,
            y: transform.y + effective_h,
        },
        Point {
            x: transform.x,
            y: transform.y + effective_h,
        },
    ];
    if transform.rotation == 0.0 {
        return raw;
    }
    let center = layer_center(transform, width, height);
    raw.map(|corner| rotate_point(corner, center, transform.rotation))
}

pub(crate) fn layer_aabb(transform: &Transform2D, width: f64, height: f64) -> (f64, f64, f64, f64) {
    let corners = layer_corners(transform, width, height);
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for corner in corners {
        min_x = min_x.min(corner.x);
        min_y = min_y.min(corner.y);
        max_x = max_x.max(corner.x);
        max_y = max_y.max(corner.y);
    }
    (min_x, min_y, max_x - min_x, max_y - min_y)
}

pub(crate) fn is_identity_transform(transform: &Transform2D) -> bool {
    transform.x == 0.0
        && transform.y == 0.0
        && transform.scale_x == 1.0
        && transform.scale_y == 1.0
        && transform.rotation == 0.0
        && !transform.flip_h
        && !transform.flip_v
}

pub(crate) fn document_to_layer_local(
    doc_x: f64,
    doc_y: f64,
    transform: &Transform2D,
    width: f64,
    height: f64,
) -> Point {
    if is_identity_transform(transform) {
        return Point { x: doc_x, y: doc_y };
    }
    let center = layer_center(transform, width, height);
    let rotated = rotate_point(
        Point {
            x: doc_x - center.x,
            y: doc_y - center.y,
        },
        Point { x: 0.0, y: 0.0 },
        -transform.rotation,
    );
    let flip_x = if transform.flip_h { -1.0 } else { 1.0 };
    let flip_y = if transform.flip_v { -1.0 } else { 1.0 };
    let sx = transform.scale_x * flip_x;
    let sy = transform.scale_y * flip_y;
    Point {
        x: (if sx != 0.0 { rotated.x / sx } else { 0.0 }) + width / 2.0,
        y: (if sy != 0.0 { rotated.y / sy } else { 0.0 }) + height / 2.0,
    }
}

/// The inverse of [`document_to_layer_local`]: layer-local pixels to document space.
pub(crate) fn layer_local_to_document(
    local_x: f64,
    local_y: f64,
    transform: &Transform2D,
    width: f64,
    height: f64,
) -> Point {
    if is_identity_transform(transform) {
        return Point {
            x: local_x,
            y: local_y,
        };
    }
    let center = layer_center(transform, width, height);
    let flip_x = if transform.flip_h { -1.0 } else { 1.0 };
    let flip_y = if transform.flip_v { -1.0 } else { 1.0 };
    let scaled = Point {
        x: (local_x - width / 2.0) * transform.scale_x * flip_x,
        y: (local_y - height / 2.0) * transform.scale_y * flip_y,
    };
    let rotated = rotate_point(scaled, Point { x: 0.0, y: 0.0 }, transform.rotation);
    Point {
        x: rotated.x + center.x,
        y: rotated.y + center.y,
    }
}

/// Hover hit test. Hover and press share the same adaptive rotate band, so
/// the cursor only promises the rotate a press will start.
pub(crate) fn detect_handle(
    point: Point,
    transform: &Transform2D,
    width: f64,
    height: f64,
    zoom: f64,
) -> Option<Handle> {
    detect_press_handle(point, transform, width, height, zoom)
}

/// Press hit test. The rotate region is the adaptive 40..96 px ring around
/// the frame; a press outside it belongs to the active tool instead (the
/// Shape tool draws again).
pub(crate) fn detect_press_handle(
    point: Point,
    transform: &Transform2D,
    width: f64,
    height: f64,
    zoom: f64,
) -> Option<Handle> {
    let screen_w = width * transform.scale_x.abs() * zoom;
    let screen_h = height * transform.scale_y.abs() * zoom;
    detect_handle_with_rotate(
        point,
        transform,
        width,
        height,
        zoom,
        adaptive_rotate_band_px(screen_w, screen_h),
    )
}

/// Whether a press landed on the 20 px top rotate pin, not the outer band.
pub(crate) fn press_on_rotate_pin(
    point: Point,
    transform: &Transform2D,
    width: f64,
    height: f64,
    zoom: f64,
) -> bool {
    let corners = layer_corners(transform, width, height);
    let top_mid = Point {
        x: (corners[0].x + corners[1].x) / 2.0,
        y: (corners[0].y + corners[1].y) / 2.0,
    };
    let center = layer_center(transform, width, height);
    let edge = (corners[1].x - corners[0].x, corners[1].y - corners[0].y);
    let mut normal = (-edge.1, edge.0);
    let length = normal.0.hypot(normal.1);
    if length <= f64::EPSILON {
        return false;
    }
    normal = (normal.0 / length, normal.1 / length);
    if normal.0 * (top_mid.x - center.x) + normal.1 * (top_mid.y - center.y) < 0.0 {
        normal = (-normal.0, -normal.1);
    }
    let zoom = zoom.max(f64::EPSILON);
    let pin = Point {
        x: top_mid.x + normal.0 * 20.0 / zoom,
        y: top_mid.y + normal.1 * 20.0 / zoom,
    };
    (point.x - pin.x).hypot(point.y - pin.y) * zoom <= 12.0
}

pub(crate) fn adaptive_rotate_band_px(width: f64, height: f64) -> f64 {
    (width.abs().min(height.abs()) * 0.15 + 24.0)
        .round()
        .clamp(40.0, 96.0)
}

fn detect_handle_with_rotate(
    point: Point,
    transform: &Transform2D,
    width: f64,
    height: f64,
    zoom: f64,
    rotate_screen_px: f64,
) -> Option<Handle> {
    let center = layer_center(transform, width, height);
    let local = rotate_point(point, center, -transform.rotation);
    let effective_w = width * transform.scale_x.abs();
    let effective_h = height * transform.scale_y.abs();
    let rect_x = transform.x;
    let rect_y = transform.y;
    let handle_hit = HANDLE_HIT_PX / zoom.max(f64::EPSILON);
    let rotate_threshold = rotate_screen_px / zoom.max(f64::EPSILON);

    let corners = [
        (Handle::Nw, rect_x, rect_y),
        (Handle::Ne, rect_x + effective_w, rect_y),
        (Handle::Se, rect_x + effective_w, rect_y + effective_h),
        (Handle::Sw, rect_x, rect_y + effective_h),
    ];
    for (id, x, y) in corners {
        if ((local.x - x).powi(2) + (local.y - y).powi(2)).sqrt() <= handle_hit {
            return Some(id);
        }
    }
    let sides = [
        (Handle::N, rect_x + effective_w / 2.0, rect_y),
        (Handle::E, rect_x + effective_w, rect_y + effective_h / 2.0),
        (Handle::S, rect_x + effective_w / 2.0, rect_y + effective_h),
        (Handle::W, rect_x, rect_y + effective_h / 2.0),
    ];
    for (id, x, y) in sides {
        if ((local.x - x).powi(2) + (local.y - y).powi(2)).sqrt() <= handle_hit {
            return Some(id);
        }
    }
    let inside = local.x >= rect_x
        && local.x <= rect_x + effective_w
        && local.y >= rect_y
        && local.y <= rect_y + effective_h;
    if inside {
        return Some(Handle::Move);
    }
    let outside = local.x < rect_x
        || local.x > rect_x + effective_w
        || local.y < rect_y
        || local.y > rect_y + effective_h;
    if outside {
        // A dead band past the corner handles keeps a resize near-miss from rotating.
        let dx = (rect_x - local.x)
            .max(local.x - (rect_x + effective_w))
            .max(0.0);
        let dy = (rect_y - local.y)
            .max(local.y - (rect_y + effective_h))
            .max(0.0);
        if dx > 0.0
            && dy > 0.0
            && dx.hypot(dy) <= (HANDLE_HIT_PX + HANDLE_DEADZONE_PX) / zoom.max(f64::EPSILON)
        {
            return None;
        }
        let expanded_left = rect_x - rotate_threshold;
        let expanded_top = rect_y - rotate_threshold;
        let expanded_w = effective_w + rotate_threshold * 2.0;
        let expanded_h = effective_h + rotate_threshold * 2.0;
        if local.x >= expanded_left
            && local.x <= expanded_left + expanded_w
            && local.y >= expanded_top
            && local.y <= expanded_top + expanded_h
        {
            return Some(Handle::Rotate);
        }
    }
    None
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AspectLock {
    Keep,
    Free,
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn apply_resize_handle(
    transform: &Transform2D,
    width: f64,
    height: f64,
    handle: Handle,
    screen_dx: f64,
    screen_dy: f64,
    aspect_lock: AspectLock,
    alt_key: bool,
) -> Transform2D {
    let rad = -transform.rotation * DEG;
    let (cos, sin) = (rad.cos(), rad.sin());
    let dx = screen_dx * cos - screen_dy * sin;
    let dy = screen_dx * sin + screen_dy * cos;

    let abs_sx = transform.scale_x.abs();
    let abs_sy = transform.scale_y.abs();
    let mut visual_w = width * abs_sx;
    let mut visual_h = height * abs_sy;
    let mut visual_x = transform.x;
    let mut visual_y = transform.y;
    let local_dx = if alt_key { dx * 2.0 } else { dx };
    let local_dy = if alt_key { dy * 2.0 } else { dy };
    let old_w = visual_w;
    let old_h = visual_h;
    let corner = handle.is_corner();
    let keep_aspect = aspect_lock == AspectLock::Keep;

    if !keep_aspect {
        if handle.contains_east() {
            visual_w = (visual_w + local_dx).max(1.0);
        }
        if handle.contains_west() {
            let dw = (-local_dx).max(1.0 - visual_w);
            visual_x -= dw;
            visual_w += dw;
        }
        if handle.contains_south() {
            visual_h = (visual_h + local_dy).max(1.0);
        }
        if handle.contains_north() {
            let dh = (-local_dy).max(1.0 - visual_h);
            visual_y -= dh;
            visual_h += dh;
        }
    }

    if keep_aspect {
        if corner {
            // Drive the factor by the two outward edge parts. The parts
            // cancel on the anti-diagonal, so NE/SW at SE keeps the size.
            let denom = old_w + old_h;
            if denom > 0.0 {
                let (out_x, out_y) = match handle {
                    Handle::Nw => (-local_dx, -local_dy),
                    Handle::Ne => (local_dx, -local_dy),
                    Handle::Se => (local_dx, local_dy),
                    Handle::Sw => (-local_dx, local_dy),
                    _ => (0.0, 0.0),
                };
                let factor = (denom + out_x + out_y) / denom;
                let factor = factor.max(1.0 / old_w).max(1.0 / old_h);
                visual_w = old_w * factor;
                visual_h = old_h * factor;
                if handle.contains_west() {
                    visual_x = transform.x + old_w - visual_w;
                }
                if handle.contains_north() {
                    visual_y = transform.y + old_h - visual_h;
                }
            }
        } else {
            let horizontal = handle == Handle::E || handle == Handle::W;
            let along = if horizontal {
                if handle == Handle::E {
                    local_dx
                } else {
                    -local_dx
                }
            } else if handle == Handle::S {
                local_dy
            } else {
                -local_dy
            };
            let base = if horizontal { old_w } else { old_h };
            let factor = (base + along) / base;
            let factor = factor.max(1.0 / old_w).max(1.0 / old_h);
            visual_w = old_w * factor;
            visual_h = old_h * factor;
            if handle == Handle::W {
                visual_x = transform.x + old_w - visual_w;
            }
            if handle == Handle::N {
                visual_y = transform.y + old_h - visual_h;
            }
            if horizontal {
                let old_center_y = transform.y + old_h / 2.0;
                visual_y = old_center_y - visual_h / 2.0;
            } else {
                let old_center_x = transform.x + old_w / 2.0;
                visual_x = old_center_x - visual_w / 2.0;
            }
        }
    }

    if alt_key {
        let old_center_x = transform.x + old_w / 2.0;
        let old_center_y = transform.y + old_h / 2.0;
        visual_x = old_center_x - visual_w / 2.0;
        visual_y = old_center_y - visual_h / 2.0;
    }

    if transform.rotation != 0.0 {
        let old_center_x = transform.x + old_w / 2.0;
        let old_center_y = transform.y + old_h / 2.0;
        let new_center_local_x = visual_x + visual_w / 2.0;
        let new_center_local_y = visual_y + visual_h / 2.0;
        let delta_local_x = new_center_local_x - old_center_x;
        let delta_local_y = new_center_local_y - old_center_y;
        let forward = transform.rotation * DEG;
        let (forward_cos, forward_sin) = (forward.cos(), forward.sin());
        let delta_visual_x = delta_local_x * forward_cos - delta_local_y * forward_sin;
        let delta_visual_y = delta_local_x * forward_sin + delta_local_y * forward_cos;
        let new_center_visual_x = old_center_x + delta_visual_x;
        let new_center_visual_y = old_center_y + delta_visual_y;
        visual_x = new_center_visual_x - visual_w / 2.0;
        visual_y = new_center_visual_y - visual_h / 2.0;
    }

    let sign_x = if transform.scale_x < 0.0 { -1.0 } else { 1.0 };
    let sign_y = if transform.scale_y < 0.0 { -1.0 } else { 1.0 };
    Transform2D {
        x: visual_x,
        y: visual_y,
        scale_x: sign_x * (visual_w / width),
        scale_y: sign_y * (visual_h / height),
        ..transform.clone()
    }
}

pub(crate) fn normalize_rotation(angle_deg: f64) -> f64 {
    let mut angle = angle_deg % 360.0;
    if angle > 180.0 {
        angle -= 360.0;
    }
    if angle < -180.0 {
        angle += 360.0;
    }
    angle
}

pub(crate) fn apply_rotation_drag(
    center: Point,
    start_point: Point,
    current_point: Point,
    start_rotation: f64,
    shift_key: bool,
) -> f64 {
    let start_angle = (start_point.y - center.y).atan2(start_point.x - center.x);
    let current_angle = (current_point.y - center.y).atan2(current_point.x - center.x);
    let delta = (current_angle - start_angle) * 180.0 / std::f64::consts::PI;
    let mut result = start_rotation + delta;
    if shift_key {
        result = (result / 15.0).round() * 15.0;
    }
    normalize_rotation(result)
}

/// Corners of an axis-aligned rectangle rotated clockwise about its centre.
/// Order is top-left, top-right, bottom-right, bottom-left before rotation.
pub(crate) fn rotated_rect_corners(
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    angle_deg: f64,
) -> [Point; 4] {
    let center = Point {
        x: x + width / 2.0,
        y: y + height / 2.0,
    };
    [
        Point { x, y },
        Point { x: x + width, y },
        Point {
            x: x + width,
            y: y + height,
        },
        Point { x, y: y + height },
    ]
    .map(|corner| rotate_point(corner, center, angle_deg))
}

/// The selection rotation pin: the top-edge midpoint plus the outward unit
/// normal of that edge, both in document space. The display pushes the pin
/// 24 screen pixels along the normal.
pub(crate) fn selection_pin(
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    angle_deg: f64,
) -> (Point, Point) {
    let corners = rotated_rect_corners(x, y, width, height, angle_deg);
    let top_mid = Point {
        x: (corners[0].x + corners[1].x) / 2.0,
        y: (corners[0].y + corners[1].y) / 2.0,
    };
    let center = Point {
        x: x + width / 2.0,
        y: y + height / 2.0,
    };
    let mut normal = Point {
        x: corners[1].y - corners[0].y,
        y: -(corners[1].x - corners[0].x),
    };
    let length = (normal.x * normal.x + normal.y * normal.y).sqrt();
    if length > f64::EPSILON {
        normal = Point {
            x: normal.x / length,
            y: normal.y / length,
        };
    }
    if normal.x * (top_mid.x - center.x) + normal.y * (top_mid.y - center.y) < 0.0 {
        normal = Point {
            x: -normal.x,
            y: -normal.y,
        };
    }
    (top_mid, normal)
}

/// Angle of a document point about a centre, in degrees (screen convention:
/// positive is clockwise because Y grows downward).
pub(crate) fn angle_about(center: Point, point: Point) -> f64 {
    (point.y - center.y).atan2(point.x - center.x) / DEG
}

/// The rotate-cursor sprite: the 32-unit SVG path
/// (`M 1 7 L 10 1 L 10 5 A 16 16 ... Z`) flattened to a polygon and rotated
/// by `angle_deg` about the sprite centre, with the pointer angle offset baked
/// into the glyph (`+45` because the base sprite tilts 45 degrees). Arcs are
/// sampled finely enough that a 24 px sprite shows no faceting.
pub(crate) fn rotate_cursor_polygon(angle_deg: f64) -> Vec<(f32, f32)> {
    fn arc_points(
        from: (f64, f64),
        to: (f64, f64),
        radius: f64,
        sweep: bool,
        out: &mut Vec<(f32, f32)>,
    ) {
        // SVG arc-to-centre (endpoint parameterization, phi = 0, y-down
        // screen space, large_arc = 0): nu = +1 when sweep differs from
        // large_arc, else -1.
        let (x1, y1) = from;
        let (x2, y2) = to;
        let dx2 = (x1 - x2) / 2.0;
        let dy2 = (y1 - y2) / 2.0;
        let d2 = dx2 * dx2 + dy2 * dy2;
        let num = radius * radius - d2;
        let nu = if sweep { 1.0 } else { -1.0 };
        let coef = if num > 0.0 && d2 > 0.0 {
            nu * (num / d2).sqrt()
        } else {
            0.0
        };
        let cx = coef * dy2 + (x1 + x2) / 2.0;
        let cy = -coef * dx2 + (y1 + y2) / 2.0;
        let a0 = (y1 - cy).atan2(x1 - cx);
        let a1 = (y2 - cy).atan2(x2 - cx);
        let mut delta = a1 - a0;
        if sweep && delta < 0.0 {
            delta += std::f64::consts::TAU;
        }
        if !sweep && delta > 0.0 {
            delta -= std::f64::consts::TAU;
        }
        let steps = ((delta.abs() / DEG).ceil() as usize).clamp(2, 32);
        for step in 1..steps {
            let t = a0 + delta * step as f64 / steps as f64;
            out.push((
                (cx + radius * t.cos()) as f32,
                (cy + radius * t.sin()) as f32,
            ));
        }
    }

    let mut points: Vec<(f32, f32)> = Vec::new();
    let mut current = (1.0_f64, 7.0_f64);
    points.push((1.0, 7.0));
    for (x, y) in [(10.0, 1.0), (10.0, 5.0)] {
        points.push((x as f32, y as f32));
        current = (x, y);
    }
    arc_points(current, (26.0, 21.0), 16.0, true, &mut points);
    current = (26.0, 21.0);
    for (x, y) in [(30.0, 21.0), (24.0, 30.0), (18.0, 21.0), (22.0, 21.0)] {
        points.push((x as f32, y as f32));
        current = (x, y);
    }
    arc_points(current, (10.0, 9.0), 12.0, false, &mut points);
    points.push((10.0, 13.0));
    let rad = (angle_deg + 45.0) * DEG;
    let (sin, cos) = rad.sin_cos();
    points
        .into_iter()
        .map(|(x, y)| {
            let px = f64::from(x) - 16.0;
            let py = f64::from(y) - 16.0;
            (
                (16.0 + px * cos - py * sin) as f32,
                (16.0 + px * sin + py * cos) as f32,
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base(overrides: impl FnOnce(&mut Transform2D)) -> Transform2D {
        let mut transform = Transform2D {
            x: 100.0,
            y: 100.0,
            scale_x: 1.0,
            scale_y: 1.0,
            rotation: 0.0,
            flip_h: false,
            flip_v: false,
        };
        overrides(&mut transform);
        transform
    }

    fn close(actual: f64, expected: f64) {
        assert!(
            (actual - expected).abs() < 1e-6,
            "expected {expected}, got {actual}"
        );
    }

    #[test]
    fn center_and_corners_match_the_pinned_cases() {
        let transform = base(|_| {});
        let center = layer_center(&transform, 200.0, 100.0);
        close(center.x, 200.0);
        close(center.y, 150.0);
        let corners = layer_corners(&transform, 200.0, 100.0);
        assert_eq!(
            corners,
            [
                Point { x: 100.0, y: 100.0 },
                Point { x: 300.0, y: 100.0 },
                Point { x: 300.0, y: 200.0 },
                Point { x: 100.0, y: 200.0 },
            ]
        );

        let rotated = base(|t| t.rotation = 90.0);
        let corners = layer_corners(&rotated, 200.0, 100.0);
        close(corners[0].x, 250.0);
        close(corners[0].y, 50.0);
        close(corners[1].x, 250.0);
        close(corners[1].y, 250.0);
        close(corners[2].x, 150.0);
        close(corners[2].y, 250.0);
        close(corners[3].x, 150.0);
        close(corners[3].y, 50.0);

        let rotated = base(|t| t.rotation = 45.0);
        let corners = layer_corners(&rotated, 200.0, 100.0);
        close(corners[0].x, 164.64466164466164);
        close(corners[0].y, 43.93398193398193);
    }

    #[test]
    fn flip_does_not_change_the_visual_rect() {
        let plain = base(|_| {});
        let flipped = base(|t| t.flip_h = true);
        assert_eq!(
            layer_corners(&plain, 200.0, 100.0),
            layer_corners(&flipped, 200.0, 100.0)
        );
        assert_eq!(
            layer_aabb(&plain, 200.0, 100.0),
            layer_aabb(&flipped, 200.0, 100.0)
        );
    }

    fn lock_test_layer(
        background: Option<bool>,
        lock_position: Option<bool>,
        lock_rotation: Option<bool>,
    ) -> PtzLayer {
        PtzLayer {
            id: "lock-test".to_owned(),
            name: "lock-test".to_owned(),
            layer_type: LayerType::Raster,
            visible: true,
            opacity: 1.0,
            locked: false,
            is_background: background,
            lock_transparency: None,
            lock_position,
            lock_rotation,
            has_adjustments: None,
            basic_adjustment: None,
            resource_id: None,
            blend_mode: photrez_core::document::content::BlendMode::Normal,
            transform: base(|_| {}),
            width: 10.0,
            height: 10.0,
            shape_params: None,
            text_data: None,
            mask: None,
            clipping_mask: None,
        }
    }

    #[test]
    fn a_text_layer_frame_is_its_ink_not_the_canvas() {
        let mut layer = lock_test_layer(None, None, None);
        layer.layer_type = LayerType::Text;
        layer.width = 800.0;
        layer.height = 600.0;
        let mut data = photrez_core::document::layer_params::TextData {
            content: "Hello".to_string(),
            font_size: 32.0,
            ..Default::default()
        };
        layer.text_data = Some(data.clone());
        let (ink_w, ink_h, _) =
            photrez_core::render::rasterize_text_preview(&data, Some(crate::INTER))
                .expect("the text ink rasterizes");
        assert_eq!(
            layer_frame_size(&layer),
            (f64::from(ink_w), f64::from(ink_h)),
            "a point text layer frames its ink, not the document-sized bitmap"
        );

        data.box_mode = TextBoxMode::Area;
        data.box_width = 120.0;
        data.box_height = 40.0;
        layer.text_data = Some(data);
        assert_eq!(
            layer_frame_size(&layer),
            (120.0, 40.0),
            "an area text layer frames the box it was drawn in"
        );
    }

    #[test]
    fn a_background_role_locks_the_axes_it_does_not_store() {
        let background = lock_test_layer(Some(true), None, None);
        assert!(effective_lock_position(&background));
        assert!(effective_lock_rotation(&background));
        assert!(!layer_can_transform(&background));

        let plain = lock_test_layer(None, None, None);
        assert!(!effective_lock_position(&plain));
        assert!(!effective_lock_rotation(&plain));
        assert!(layer_can_transform(&plain));

        let unlocked = lock_test_layer(Some(true), Some(false), Some(false));
        assert!(!effective_lock_position(&unlocked));
        assert!(!effective_lock_rotation(&unlocked));
        assert!(layer_can_transform(&unlocked));
    }

    #[test]
    fn local_document_round_trips_a_rotated_scaled_layer() {
        let transform = base(|t| {
            t.scale_x = 1.5;
            t.scale_y = 0.75;
            t.rotation = 33.0;
        });
        let local = Point { x: 12.0, y: 7.0 };
        let document = layer_local_to_document(local.x, local.y, &transform, 200.0, 100.0);
        let back = document_to_layer_local(document.x, document.y, &transform, 200.0, 100.0);
        close(back.x, local.x);
        close(back.y, local.y);
    }

    #[test]
    fn identity_mapping_keeps_the_input_point_byte_identical() {
        let identity = Transform2D {
            x: 0.0,
            y: 0.0,
            scale_x: 1.0,
            scale_y: 1.0,
            rotation: 0.0,
            flip_h: false,
            flip_v: false,
        };
        let point = document_to_layer_local(0.1, 1234.5678, &identity, 200.0, 100.0);
        assert_eq!((point.x, point.y), (0.1, 1234.5678));
        let back = layer_local_to_document(point.x, point.y, &identity, 200.0, 100.0);
        assert_eq!((back.x, back.y), (0.1, 1234.5678));
    }

    #[test]
    fn document_local_round_trips_flip_and_scale() {
        let transform = base(|t| {
            t.scale_x = 2.0;
            t.flip_h = true;
            t.rotation = 30.0;
        });
        let local = document_to_layer_local(150.0, 140.0, &transform, 200.0, 100.0);
        assert!(local.x.is_finite() && local.y.is_finite());
        let center = layer_center(&transform, 200.0, 100.0);
        let at_center = document_to_layer_local(center.x, center.y, &transform, 200.0, 100.0);
        close(at_center.x, 100.0);
        close(at_center.y, 50.0);
    }

    /// A cursor must only promise the rotate a press starts: the hover and
    /// press tests share one adaptive band. The old 250 px hover band showed
    /// rotate far outside the 40..96 px press ring.
    #[test]
    fn hover_and_press_share_the_rotate_band() {
        let transform = base(|_| {});
        let close = Point { x: 335.0, y: 150.0 };
        let far = Point { x: 500.0, y: 150.0 };
        assert_eq!(
            detect_handle(close, &transform, 200.0, 100.0, 1.0),
            Some(Handle::Rotate)
        );
        assert_eq!(
            detect_press_handle(close, &transform, 200.0, 100.0, 1.0),
            Some(Handle::Rotate)
        );
        assert_eq!(detect_handle(far, &transform, 200.0, 100.0, 1.0), None);
        assert_eq!(
            detect_press_handle(far, &transform, 200.0, 100.0, 1.0),
            None
        );
    }

    #[test]
    fn the_handle_deadzone_precedes_the_rotate_ring() {
        let transform = base(|_| {});
        // 14px diagonally past the NW corner: past the handle, inside the dead band.
        assert_eq!(
            detect_press_handle(Point { x: 86.0, y: 86.0 }, &transform, 200.0, 100.0, 1.0),
            None,
            "a corner near-miss must not flip from resize to rotate"
        );
        // The 24px top rotate pin stays inside the adaptive ring.
        assert_eq!(
            detect_press_handle(Point { x: 200.0, y: 76.0 }, &transform, 200.0, 100.0, 1.0),
            Some(Handle::Rotate)
        );
        // Side handles keep their immediate ring: 20px left of the W handle.
        assert_eq!(
            detect_press_handle(Point { x: 80.0, y: 150.0 }, &transform, 200.0, 100.0, 1.0),
            Some(Handle::Rotate)
        );
        // Screen px: 9.19 doc px from the corner is 18.4 px at 2x zoom.
        assert_eq!(
            detect_press_handle(Point { x: 93.5, y: 93.5 }, &transform, 200.0, 100.0, 2.0),
            None
        );
    }

    #[test]
    fn detect_handle_selects_corners_sides_move_and_rotate() {
        let transform = base(|_| {});
        assert_eq!(
            detect_handle(Point { x: 100.0, y: 100.0 }, &transform, 200.0, 100.0, 1.0),
            Some(Handle::Nw)
        );
        assert_eq!(
            detect_handle(Point { x: 300.0, y: 150.0 }, &transform, 200.0, 100.0, 1.0),
            Some(Handle::E)
        );
        assert_eq!(
            detect_handle(Point { x: 200.0, y: 150.0 }, &transform, 200.0, 100.0, 1.0),
            Some(Handle::Move)
        );
        assert_eq!(
            detect_handle(Point { x: 200.0, y: 235.0 }, &transform, 200.0, 100.0, 1.0),
            Some(Handle::Rotate)
        );
        assert_eq!(
            detect_handle(
                Point {
                    x: -500.0,
                    y: -500.0
                },
                &transform,
                200.0,
                100.0,
                1.0
            ),
            None
        );
    }

    #[test]
    fn resize_keeps_flip_and_updates_scale() {
        let transform = base(|t| t.flip_h = true);
        let resized = apply_resize_handle(
            &transform,
            200.0,
            100.0,
            Handle::Se,
            50.0,
            0.0,
            AspectLock::Free,
            false,
        );
        assert!(resized.scale_x > 0.0);
        assert!(resized.flip_h);
        let resized = apply_resize_handle(
            &transform,
            200.0,
            100.0,
            Handle::Se,
            50.0,
            0.0,
            AspectLock::Keep,
            false,
        );
        assert!(resized.scale_x > 0.0);
        assert!(resized.flip_h);
    }

    #[test]
    fn free_resize_west_and_north_clamps_to_minimum_one_pixel() {
        let transform = base(|_| {});
        let shrunk_w = apply_resize_handle(
            &transform,
            100.0,
            100.0,
            Handle::W,
            150.0,
            0.0,
            AspectLock::Free,
            false,
        );
        assert!(
            (100.0 * shrunk_w.scale_x.abs() - 1.0).abs() < 1e-6,
            "west free resize must clamp width to 1px"
        );
        let shrunk_n = apply_resize_handle(
            &transform,
            100.0,
            100.0,
            Handle::N,
            0.0,
            150.0,
            AspectLock::Free,
            false,
        );
        assert!(
            (100.0 * shrunk_n.scale_y.abs() - 1.0).abs() < 1e-6,
            "north free resize must clamp height to 1px"
        );
    }

    #[test]
    fn se_corner_drag_along_the_diagonal_is_monotonic() {
        // Drag the SE corner outward along the diagonal in equal steps; the
        // visual size must grow monotonically and the SE corner must track
        // the pointer.
        let transform = base(|_| {});
        let mut last = 0.0;
        for step in 0..=8 {
            let d = step as f64 * 10.0;
            let resized = apply_resize_handle(
                &transform,
                200.0,
                100.0,
                Handle::Se,
                d,
                d / 2.0,
                AspectLock::Keep,
                false,
            );
            let w = 200.0 * resized.scale_x.abs();
            let h = 100.0 * resized.scale_y.abs();
            println!(
                "step {step}: dx={d} dy={} -> w={w} h={h} x={} y={}",
                d / 2.0,
                resized.x,
                resized.y
            );
            assert!(w >= last, "width must not shrink while dragging out");
            last = w;
            // SE corner should sit at start SE (300,200) + (d, d/2).
            let corner_x = resized.x + w;
            let corner_y = resized.y + h;
            assert!(
                (corner_x - (300.0 + d)).abs() < 1e-6
                    && (corner_y - (200.0 + d / 2.0)).abs() < 1e-6,
                "SE corner tracks the pointer"
            );
            // Aspect preserved.
            assert!((w / h - 2.0).abs() < 1e-6, "aspect ratio stays 2:1");
            // NW anchor stays fixed.
            assert!((resized.x - 100.0).abs() < 1e-6 && (resized.y - 100.0).abs() < 1e-6);
        }
    }

    #[test]
    fn se_corner_drag_along_the_anti_diagonal_keeps_the_size() {
        // The anti-diagonal through SE is NE and SW. A move along it must
        // keep the size of the layer.
        let transform = base(|_| {});
        for (dx, dy) in [(40.0, -40.0), (-40.0, 40.0)] {
            let resized = apply_resize_handle(
                &transform,
                200.0,
                100.0,
                Handle::Se,
                dx,
                dy,
                AspectLock::Keep,
                false,
            );
            assert!(
                (resized.scale_x - 1.0).abs() < 1e-9,
                "NE/SW must not change the width scale"
            );
            assert!(
                (resized.scale_y - 1.0).abs() < 1e-9,
                "NE/SW must not change the height scale"
            );
            assert!(
                (resized.x - 100.0).abs() < 1e-9 && (resized.y - 100.0).abs() < 1e-9,
                "the anchor must stay fixed"
            );
        }
    }

    #[test]
    fn rotation_drag_normalizes_and_snaps() {
        let center = Point { x: 0.0, y: 0.0 };
        let start = Point { x: 10.0, y: 0.0 };
        let current = Point { x: 0.0, y: 10.0 };
        close(
            apply_rotation_drag(center, start, current, 0.0, false),
            90.0,
        );
        close(apply_rotation_drag(center, start, current, 0.0, true), 90.0);
        close(
            apply_rotation_drag(center, start, Point { x: 10.0, y: 1.0 }, 179.0, false),
            normalize_rotation(179.0 + (1.0f64).atan2(10.0) * 180.0 / std::f64::consts::PI),
        );
    }
}
