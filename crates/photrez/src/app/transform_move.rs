//! Move-tool transform session: frame move, eight-handle resize, rotation.
//! One history entry per gesture: `TransformLayer` or `GroupTransformLayers`.

use gpui_kit::Context;
use photrez_core::document::content::{LayerType, Transform2D};
use photrez_core::protocol::{Command, TransformPatch};

use crate::app::transform_geometry::{
    AspectLock, Handle, Point, apply_resize_handle, apply_rotation_drag, detect_press_handle,
    effective_lock_position, effective_lock_rotation, layer_center,
};
use crate::display::canvas_bridge::{SmartGuide, SmartGuideKind};
use crate::state::LayerTransformReadout;

use super::App;

fn resize_aspect_lock(constrain_ratio: bool, shift: bool) -> AspectLock {
    let keep = if constrain_ratio { !shift } else { shift };
    if keep {
        AspectLock::Keep
    } else {
        AspectLock::Free
    }
}

/// Axis-aligned document-space bounds: (x, y, width, height).
pub(super) type LayerBounds = (f64, f64, f64, f64);

#[derive(Clone, Copy, Debug)]
pub(crate) struct SnapRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub kind: SmartGuideKind,
    pub priority: u8,
}

#[derive(Clone, Debug)]
pub(crate) struct SnapOutcome {
    pub dx: f64,
    pub dy: f64,
    pub x_guides: Vec<SmartGuide>,
    pub y_guides: Vec<SmartGuide>,
}

/// Which target sets a Move/resize gesture may snap to.
#[derive(Clone, Copy)]
struct SnapTargets {
    layers: bool,
    canvas: bool,
}

fn patch_of(transform: &Transform2D) -> TransformPatch {
    TransformPatch {
        x: transform.x,
        y: transform.y,
        scale_x: transform.scale_x,
        scale_y: transform.scale_y,
        rotation: transform.rotation,
        flip_h: Some(transform.flip_h),
        flip_v: Some(transform.flip_v),
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum TransformMode {
    Move,
    Resize(Handle),
    Rotate,
}

#[derive(Clone, Debug)]
pub(crate) struct GroupMember {
    pub id: String,
    pub start: Transform2D,
    pub width: f64,
    pub height: f64,
    pub lock_position: bool,
    pub lock_rotation: bool,
    pub background: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct GroupTransformDrag {
    pub members: Vec<GroupMember>,
    pub group_start: (f64, f64, f64, f64),
    pub mode: TransformMode,
    pub start_doc: Point,
    pub previews: Vec<(String, Transform2D)>,
    pub snapped_x: bool,
    pub snapped_y: bool,
    pub rotated_from_pin: bool,
    pub alt_duplicate_pending: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct TransformDrag {
    pub layer_id: String,
    pub start: Transform2D,
    pub width: f64,
    pub height: f64,
    pub mode: TransformMode,
    pub start_doc: Point,
    pub preview: Transform2D,
    pub lock_position: bool,
    pub snapped_x: bool,
    pub snapped_y: bool,
    pub rotated_from_pin: bool,
    pub alt_duplicate_pending: bool,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct TransformDragUpdate {
    pub point: (f64, f64),
    pub screen: (f32, f32),
    pub shift: bool,
    pub alt: bool,
    pub bypass_snap: bool,
}

fn nearly_equal(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-9
}

fn axis_points(origin: f64, extent: f64) -> [f64; 3] {
    [origin, origin + extent, origin + extent / 2.0]
}

fn resize_snap_probe(aabb: LayerBounds, handle: Handle, alt: bool) -> LayerBounds {
    if alt {
        return aabb;
    }
    let (x, y, w, h) = aabb;
    let (px, pw) = match handle {
        Handle::E | Handle::Ne | Handle::Se => (x + w, 0.0),
        Handle::W | Handle::Nw | Handle::Sw => (x, 0.0),
        _ => (x, w),
    };
    let (py, ph) = match handle {
        Handle::S | Handle::Se | Handle::Sw => (y + h, 0.0),
        Handle::N | Handle::Ne | Handle::Nw => (y, 0.0),
        _ => (y, h),
    };
    (px, py, pw, ph)
}

struct ResizeSnapInput {
    handle: Handle,
    aspect_lock: AspectLock,
    size: (f64, f64),
    raw_delta: (f64, f64),
    snap_delta: (f64, f64),
    hits: (bool, bool),
}

fn resize_snapped_deltas(input: ResizeSnapInput) -> (f64, f64) {
    let (width, height) = input.size;
    let (raw_dx, raw_dy) = input.raw_delta;
    let (snap_dx, snap_dy) = input.snap_delta;
    let (hit_x, hit_y) = input.hits;
    if input.aspect_lock == AspectLock::Keep
        && input.handle.is_corner()
        && width > 0.0
        && height > 0.0
    {
        let sign_x = if matches!(input.handle, Handle::E | Handle::Ne | Handle::Se) {
            1.0
        } else {
            -1.0
        };
        let sign_y = if matches!(input.handle, Handle::S | Handle::Se | Handle::Sw) {
            1.0
        } else {
            -1.0
        };
        if hit_x && !hit_y {
            let eff_dx = raw_dx + snap_dx;
            let eff_dy = raw_dy + sign_y * (snap_dx * sign_x) * (height / width);
            return (eff_dx, eff_dy);
        }
        if hit_y && !hit_x {
            let eff_dy = raw_dy + snap_dy;
            let eff_dx = raw_dx + sign_x * (snap_dy * sign_y) * (width / height);
            return (eff_dx, eff_dy);
        }
    }
    (raw_dx + snap_dx, raw_dy + snap_dy)
}

fn format_gap_label(gap: f64) -> String {
    format!("{}px", gap.round() as i64)
}

/// Compute edge/center alignment and equal-spacing gap snapping in document space.
pub(crate) fn compute_smart_snap(
    moving: SnapRect,
    targets: &[SnapRect],
    threshold_x: f64,
    threshold_y: f64,
) -> Option<SnapOutcome> {
    let moving_x = axis_points(moving.x, moving.width);
    let moving_y = axis_points(moving.y, moving.height);

    let mut best_dx = 0.0;
    let mut best_dx_dist = f64::INFINITY;
    let mut best_dx_priority: i16 = -1;
    let mut best_dx_guides: Vec<SmartGuide> = Vec::new();

    let mut best_dy = 0.0;
    let mut best_dy_dist = f64::INFINITY;
    let mut best_dy_priority: i16 = -1;
    let mut best_dy_guides: Vec<SmartGuide> = Vec::new();

    for target in targets {
        let target_x = axis_points(target.x, target.width);
        let target_y = axis_points(target.y, target.height);
        let priority = i16::from(target.priority);

        for (moving_index, &moving_pos) in moving_x.iter().enumerate() {
            for (target_index, &target_pos) in target_x.iter().enumerate() {
                let delta = target_pos - moving_pos;
                let dist = delta.abs();
                let is_closer = dist < best_dx_dist - 0.001;
                let is_tie_higher =
                    (dist - best_dx_dist).abs() <= 0.001 && priority > best_dx_priority;
                if dist <= threshold_x && (is_closer || is_tie_higher) {
                    best_dx_dist = dist;
                    best_dx_priority = priority;
                    best_dx = delta;
                    let line_y1 = moving.y.min(target.y) - 10.0;
                    let line_y2 = (moving.y + moving.height).max(target.y + target.height) + 10.0;
                    best_dx_guides = vec![SmartGuide {
                        x1: target_pos,
                        y1: line_y1,
                        x2: target_pos,
                        y2: line_y2,
                        kind: target.kind,
                        is_dashed: moving_index != 2 && target_index != 2,
                        label: None,
                    }];
                }
            }
        }

        for (moving_index, &moving_pos) in moving_y.iter().enumerate() {
            for (target_index, &target_pos) in target_y.iter().enumerate() {
                let delta = target_pos - moving_pos;
                let dist = delta.abs();
                let is_closer = dist < best_dy_dist - 0.001;
                let is_tie_higher =
                    (dist - best_dy_dist).abs() <= 0.001 && priority > best_dy_priority;
                if dist <= threshold_y && (is_closer || is_tie_higher) {
                    best_dy_dist = dist;
                    best_dy_priority = priority;
                    best_dy = delta;
                    let line_x1 = moving.x.min(target.x) - 10.0;
                    let line_x2 = (moving.x + moving.width).max(target.x + target.width) + 10.0;
                    best_dy_guides = vec![SmartGuide {
                        x1: line_x1,
                        y1: target_pos,
                        x2: line_x2,
                        y2: target_pos,
                        kind: target.kind,
                        is_dashed: moving_index != 2 && target_index != 2,
                        label: None,
                    }];
                }
            }
        }
    }

    let static_layers: Vec<SnapRect> = targets
        .iter()
        .copied()
        .filter(|target| {
            target.kind == SmartGuideKind::Layer
                && target.x.is_finite()
                && target.y.is_finite()
                && target.width.is_finite()
                && target.height.is_finite()
                && target.width > 0.0
                && target.height > 0.0
        })
        .collect();

    if static_layers.len() >= 2 {
        let gap_priority: i16 = 1;

        let mut sorted_x = static_layers.clone();
        sorted_x.sort_by(|a, b| a.x.total_cmp(&b.x));
        for i in 0..sorted_x.len().saturating_sub(1) {
            let first = sorted_x[i];
            for j in (i + 1)..sorted_x.len() {
                let second = sorted_x[j];
                if first.x + first.width > second.x {
                    continue;
                }
                let y_overlap = first.y.max(second.y)
                    < (first.y + first.height).min(second.y + second.height) + 40.0;
                if !y_overlap {
                    continue;
                }
                let has_intervening = sorted_x.iter().enumerate().any(|(k_idx, other)| {
                    k_idx != i
                        && k_idx != j
                        && other.x >= first.x + first.width
                        && other.x + other.width <= second.x
                        && first.y.max(other.y)
                            < (first.y + first.height).min(other.y + other.height) + 40.0
                });
                if has_intervening {
                    continue;
                }
                let gap = second.x - (first.x + first.width);
                if gap >= 2.0 {
                    let mid_y =
                        ((first.y + first.height / 2.0) + (second.y + second.height / 2.0)) / 2.0;
                    let label = format_gap_label(gap);

                    let d_right = (second.x + second.width + gap) - moving.x;
                    let dist_right = d_right.abs();
                    if dist_right <= threshold_x
                        && (dist_right < best_dx_dist - 0.001
                            || ((dist_right - best_dx_dist).abs() <= 0.001
                                && gap_priority > best_dx_priority))
                    {
                        best_dx_dist = dist_right;
                        best_dx_priority = gap_priority;
                        best_dx = d_right;
                        best_dx_guides = vec![
                            SmartGuide {
                                x1: first.x + first.width,
                                y1: mid_y,
                                x2: second.x,
                                y2: mid_y,
                                kind: SmartGuideKind::Gap,
                                is_dashed: false,
                                label: Some(label.clone()),
                            },
                            SmartGuide {
                                x1: second.x + second.width,
                                y1: mid_y,
                                x2: second.x + second.width + gap,
                                y2: mid_y,
                                kind: SmartGuideKind::Gap,
                                is_dashed: false,
                                label: Some(label.clone()),
                            },
                        ];
                    }

                    let d_left = (first.x - moving.width - gap) - moving.x;
                    let dist_left = d_left.abs();
                    if dist_left <= threshold_x
                        && (dist_left < best_dx_dist - 0.001
                            || ((dist_left - best_dx_dist).abs() <= 0.001
                                && gap_priority > best_dx_priority))
                    {
                        best_dx_dist = dist_left;
                        best_dx_priority = gap_priority;
                        best_dx = d_left;
                        best_dx_guides = vec![
                            SmartGuide {
                                x1: first.x - gap,
                                y1: mid_y,
                                x2: first.x,
                                y2: mid_y,
                                kind: SmartGuideKind::Gap,
                                is_dashed: false,
                                label: Some(label.clone()),
                            },
                            SmartGuide {
                                x1: first.x + first.width,
                                y1: mid_y,
                                x2: second.x,
                                y2: mid_y,
                                kind: SmartGuideKind::Gap,
                                is_dashed: false,
                                label: Some(label.clone()),
                            },
                        ];
                    }

                    if gap > moving.width + 4.0 {
                        let mid_gap = (gap - moving.width) / 2.0;
                        let d_mid = (first.x + first.width + mid_gap) - moving.x;
                        let dist_mid = d_mid.abs();
                        if dist_mid <= threshold_x
                            && (dist_mid < best_dx_dist - 0.001
                                || ((dist_mid - best_dx_dist).abs() <= 0.001
                                    && gap_priority > best_dx_priority))
                        {
                            best_dx_dist = dist_mid;
                            best_dx_priority = gap_priority;
                            best_dx = d_mid;
                            let mid_label = format_gap_label(mid_gap);
                            best_dx_guides = vec![
                                SmartGuide {
                                    x1: first.x + first.width,
                                    y1: mid_y,
                                    x2: first.x + first.width + mid_gap,
                                    y2: mid_y,
                                    kind: SmartGuideKind::Gap,
                                    is_dashed: false,
                                    label: Some(mid_label.clone()),
                                },
                                SmartGuide {
                                    x1: first.x + first.width + mid_gap + moving.width,
                                    y1: mid_y,
                                    x2: second.x,
                                    y2: mid_y,
                                    kind: SmartGuideKind::Gap,
                                    is_dashed: false,
                                    label: Some(mid_label),
                                },
                            ];
                        }
                    }
                }
                break;
            }
        }

        let mut sorted_y = static_layers;
        sorted_y.sort_by(|a, b| a.y.total_cmp(&b.y));
        for i in 0..sorted_y.len().saturating_sub(1) {
            let first = sorted_y[i];
            for j in (i + 1)..sorted_y.len() {
                let second = sorted_y[j];
                if first.y + first.height > second.y {
                    continue;
                }
                let x_overlap = first.x.max(second.x)
                    < (first.x + first.width).min(second.x + second.width) + 40.0;
                if !x_overlap {
                    continue;
                }
                let has_intervening = sorted_y.iter().enumerate().any(|(k_idx, other)| {
                    k_idx != i
                        && k_idx != j
                        && other.y >= first.y + first.height
                        && other.y + other.height <= second.y
                        && first.x.max(other.x)
                            < (first.x + first.width).min(other.x + other.width) + 40.0
                });
                if has_intervening {
                    continue;
                }
                let gap = second.y - (first.y + first.height);
                if gap >= 2.0 {
                    let mid_x =
                        ((first.x + first.width / 2.0) + (second.x + second.width / 2.0)) / 2.0;
                    let label = format_gap_label(gap);

                    let d_bottom = (second.y + second.height + gap) - moving.y;
                    let dist_bottom = d_bottom.abs();
                    if dist_bottom <= threshold_y
                        && (dist_bottom < best_dy_dist - 0.001
                            || ((dist_bottom - best_dy_dist).abs() <= 0.001
                                && gap_priority > best_dy_priority))
                    {
                        best_dy_dist = dist_bottom;
                        best_dy_priority = gap_priority;
                        best_dy = d_bottom;
                        best_dy_guides = vec![
                            SmartGuide {
                                x1: mid_x,
                                y1: first.y + first.height,
                                x2: mid_x,
                                y2: second.y,
                                kind: SmartGuideKind::Gap,
                                is_dashed: false,
                                label: Some(label.clone()),
                            },
                            SmartGuide {
                                x1: mid_x,
                                y1: second.y + second.height,
                                x2: mid_x,
                                y2: second.y + second.height + gap,
                                kind: SmartGuideKind::Gap,
                                is_dashed: false,
                                label: Some(label.clone()),
                            },
                        ];
                    }

                    let d_top = (first.y - moving.height - gap) - moving.y;
                    let dist_top = d_top.abs();
                    if dist_top <= threshold_y
                        && (dist_top < best_dy_dist - 0.001
                            || ((dist_top - best_dy_dist).abs() <= 0.001
                                && gap_priority > best_dy_priority))
                    {
                        best_dy_dist = dist_top;
                        best_dy_priority = gap_priority;
                        best_dy = d_top;
                        best_dy_guides = vec![
                            SmartGuide {
                                x1: mid_x,
                                y1: first.y - gap,
                                x2: mid_x,
                                y2: first.y,
                                kind: SmartGuideKind::Gap,
                                is_dashed: false,
                                label: Some(label.clone()),
                            },
                            SmartGuide {
                                x1: mid_x,
                                y1: first.y + first.height,
                                x2: mid_x,
                                y2: second.y,
                                kind: SmartGuideKind::Gap,
                                is_dashed: false,
                                label: Some(label.clone()),
                            },
                        ];
                    }

                    if gap > moving.height + 4.0 {
                        let mid_gap = (gap - moving.height) / 2.0;
                        let d_mid = (first.y + first.height + mid_gap) - moving.y;
                        let dist_mid = d_mid.abs();
                        if dist_mid <= threshold_y
                            && (dist_mid < best_dy_dist - 0.001
                                || ((dist_mid - best_dy_dist).abs() <= 0.001
                                    && gap_priority > best_dy_priority))
                        {
                            best_dy_dist = dist_mid;
                            best_dy_priority = gap_priority;
                            best_dy = d_mid;
                            let mid_label = format_gap_label(mid_gap);
                            best_dy_guides = vec![
                                SmartGuide {
                                    x1: mid_x,
                                    y1: first.y + first.height,
                                    x2: mid_x,
                                    y2: first.y + first.height + mid_gap,
                                    kind: SmartGuideKind::Gap,
                                    is_dashed: false,
                                    label: Some(mid_label.clone()),
                                },
                                SmartGuide {
                                    x1: mid_x,
                                    y1: first.y + first.height + mid_gap + moving.height,
                                    x2: mid_x,
                                    y2: second.y,
                                    kind: SmartGuideKind::Gap,
                                    is_dashed: false,
                                    label: Some(mid_label),
                                },
                            ];
                        }
                    }
                }
                break;
            }
        }
    }

    if best_dx_guides.is_empty() && best_dy_guides.is_empty() {
        return None;
    }
    Some(SnapOutcome {
        dx: if best_dx_guides.is_empty() {
            0.0
        } else {
            best_dx
        },
        dy: if best_dy_guides.is_empty() {
            0.0
        } else {
            best_dy
        },
        x_guides: best_dx_guides,
        y_guides: best_dy_guides,
    })
}

fn resolve_snap_outcome(
    outcome: SnapOutcome,
    constrained_axis: Option<(f64, f64)>,
) -> (f64, f64, Vec<SmartGuide>, bool, bool) {
    if let Some((axis_x, axis_y)) = constrained_axis {
        let mut best: Option<(f64, bool)> = None;
        for (delta, component, is_x, has_guides) in [
            (outcome.dx, axis_x, true, !outcome.x_guides.is_empty()),
            (outcome.dy, axis_y, false, !outcome.y_guides.is_empty()),
        ] {
            if has_guides && component.abs() > 1e-9 {
                let step = delta / component;
                if best.is_none_or(|(best_step, _)| step.abs() < best_step.abs()) {
                    best = Some((step, is_x));
                }
            }
        }
        if let Some((step, is_x)) = best {
            let guides = if is_x {
                outcome.x_guides
            } else {
                outcome.y_guides
            };
            return (axis_x * step, axis_y * step, guides, is_x, !is_x);
        }
        return (0.0, 0.0, Vec::new(), false, false);
    }
    let snapped_x = !outcome.x_guides.is_empty();
    let snapped_y = !outcome.y_guides.is_empty();
    let mut guides = outcome.x_guides;
    guides.extend(outcome.y_guides);
    (outcome.dx, outcome.dy, guides, snapped_x, snapped_y)
}

/// A no-op update (click without drag, or a drag back to origin) is not a history entry.
fn transforms_equal(a: &Transform2D, b: &Transform2D) -> bool {
    nearly_equal(a.x, b.x)
        && nearly_equal(a.y, b.y)
        && nearly_equal(a.scale_x, b.scale_x)
        && nearly_equal(a.scale_y, b.scale_y)
        && nearly_equal(a.rotation, b.rotation)
        && a.flip_h == b.flip_h
        && a.flip_v == b.flip_v
}

fn mode_for_handle(handle: Handle) -> TransformMode {
    match handle {
        Handle::Move => TransformMode::Move,
        Handle::Rotate => TransformMode::Rotate,
        other => TransformMode::Resize(other),
    }
}

/// Rotate a member's centre about the group centre, adding the delta to its own rotation.
fn rotated_member(member: &GroupMember, group_center: Point, delta: f64) -> Transform2D {
    let radians = delta * crate::app::transform_geometry::DEG;
    let (cos, sin) = (radians.cos(), radians.sin());
    let half_w = member.width * member.start.scale_x.abs() / 2.0;
    let half_h = member.height * member.start.scale_y.abs() / 2.0;
    let relative_x = member.start.x + half_w - group_center.x;
    let relative_y = member.start.y + half_h - group_center.y;
    let new_x = relative_x * cos - relative_y * sin;
    let new_y = relative_x * sin + relative_y * cos;
    Transform2D {
        x: group_center.x + new_x - half_w,
        y: group_center.y + new_y - half_h,
        rotation: member.start.rotation + delta,
        ..member.start.clone()
    }
}

/// Whether a group member takes part in a mode's edit.
fn member_answers_mode(member: &GroupMember, mode: TransformMode) -> bool {
    match mode {
        TransformMode::Move => !member.lock_position,
        TransformMode::Rotate => !member.lock_rotation,
        TransformMode::Resize(_) => !(member.background && member.lock_position),
    }
}

/// Whether a layer accepts a mode's edit: unlocked and not locked on that axis.
fn layer_answers_mode(
    layer: &photrez_core::document::content::PtzLayer,
    mode: TransformMode,
) -> bool {
    if layer.locked {
        return false;
    }
    match mode {
        TransformMode::Move => !effective_lock_position(layer),
        TransformMode::Rotate => !effective_lock_rotation(layer),
        TransformMode::Resize(_) => {
            !(layer.is_background == Some(true) && effective_lock_position(layer))
        }
    }
}

impl App {
    fn mode_is_allowed(&self, mode: TransformMode, cx: &Context<Self>) -> bool {
        self.state.read(cx).show_transform_controls || mode == TransformMode::Move
    }

    /// Move-bar readout for the same layer the frame, align group, and Reset act on.
    pub(crate) fn transform_readout(
        &self,
        cx: &gpui_kit::App,
    ) -> Option<crate::state::LayerTransformReadout> {
        let (_, layer) = self.selected_layer_for_cursor(cx).ok()?;
        let (frame_w, frame_h) = crate::app::transform_geometry::layer_frame_size(&layer);
        Some(LayerTransformReadout {
            x: layer.transform.x,
            y: layer.transform.y,
            width: frame_w * layer.transform.scale_x,
            height: frame_h * layer.transform.scale_y,
            rotation: layer.transform.rotation,
            scale_x: layer.transform.scale_x,
            scale_y: layer.transform.scale_y,
            locked: layer.locked,
            lock_position: effective_lock_position(&layer),
            lock_rotation: effective_lock_rotation(&layer),
            background: layer.is_background.unwrap_or(false),
            flipped: layer.transform.flip_h || layer.transform.flip_v,
        })
    }

    /// Commit one field (`num-*`/`prop-*`): the absolute patch carries the whole
    /// transform, flip flags stay `None` to keep mirroring, and W/H pixels scale
    /// against source size (a held ratio carries the other axis).
    pub(crate) fn set_transform_field(
        &mut self,
        id: &'static str,
        value: f64,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let (doc_id, layer) = self.selected_layer_for_cursor(cx)?;
        let axis = id.chars().next_back().unwrap_or(' ');
        let blocked = layer.locked
            || (matches!(axis, 'x' | 'y') && effective_lock_position(&layer))
            || (axis == 'r' && effective_lock_rotation(&layer))
            || (matches!(axis, 'w' | 'h')
                && layer.is_background == Some(true)
                && effective_lock_position(&layer));
        if blocked || !value.is_finite() {
            return Ok(());
        }
        let constrain = self.state.read(cx).constrain_ratio;
        let mut scale_x = layer.transform.scale_x;
        let mut scale_y = layer.transform.scale_y;
        if matches!(axis, 'w' | 'h') {
            let (frame_w, frame_h) = crate::app::transform_geometry::layer_frame_size(&layer);
            let source = if axis == 'w' { frame_w } else { frame_h };
            if value <= 0. || source <= 0. {
                return Ok(());
            }
            let next = value / source;
            let old = if axis == 'w' {
                layer.transform.scale_x
            } else {
                layer.transform.scale_y
            };
            let factor = if old.abs() > f64::EPSILON {
                next / old.abs()
            } else {
                1.0
            };
            if axis == 'w' {
                scale_x = next;
                if constrain {
                    scale_y *= factor;
                }
            } else {
                scale_y = next;
                if constrain {
                    scale_x *= factor;
                }
            }
        }
        let transform = TransformPatch {
            x: if axis == 'x' {
                value
            } else {
                layer.transform.x
            },
            y: if axis == 'y' {
                value
            } else {
                layer.transform.y
            },
            scale_x,
            scale_y,
            rotation: if axis == 'r' {
                value
            } else {
                layer.transform.rotation
            },
            flip_h: None,
            flip_v: None,
        };
        let unchanged = nearly_equal(transform.x, layer.transform.x)
            && nearly_equal(transform.y, layer.transform.y)
            && nearly_equal(transform.scale_x, layer.transform.scale_x)
            && nearly_equal(transform.scale_y, layer.transform.scale_y)
            && nearly_equal(transform.rotation, layer.transform.rotation);
        if unchanged {
            return Ok(());
        }
        self.apply_core_command(
            &doc_id,
            Command::TransformLayer {
                id: layer.id,
                transform,
            },
            true,
            cx,
        )
    }

    #[cfg(test)]
    pub(crate) fn selected_transform_for_test(
        &self,
        cx: &gpui_kit::App,
    ) -> Option<(f64, f64, f64, f64, f64)> {
        let doc_id = self.active_document.as_ref()?.doc_id.clone();
        let content = self
            .sessions
            .get(&doc_id)?
            .loaded_document()
            .content_snapshot();
        let state = self.state.read(cx);
        let selected = state
            .layers
            .iter()
            .find(|row| row.id == state.selected_layer)
            .and_then(|row| row.core_id.clone());
        let layer = selected
            .as_deref()
            .and_then(|core_id| content.layers.iter().find(|layer| layer.id == core_id))
            .or_else(|| content.layers.first())?;
        Some((
            layer.transform.x,
            layer.transform.y,
            layer.transform.scale_x,
            layer.transform.scale_y,
            layer.transform.rotation,
        ))
    }

    #[cfg(test)]
    pub(crate) fn snap_guides_for_test(&self) -> Vec<(bool, f64)> {
        self.snap_guides
            .iter()
            .map(SmartGuide::axis_position)
            .collect()
    }

    #[cfg(test)]
    pub(crate) fn smart_guides_for_test(&self) -> &[SmartGuide] {
        &self.snap_guides
    }

    #[cfg(test)]
    pub(crate) fn transform_drag_for_test(&self) -> Option<&TransformDrag> {
        self.transform_drag.as_ref()
    }

    #[cfg(test)]
    pub(crate) fn group_frame_for_test(&self, cx: &Context<Self>) -> Option<LayerBounds> {
        self.group_members(cx).map(|(_, bounds)| bounds)
    }

    /// Start a transform gesture when the pointer hits a handle or the frame of
    /// the selected layer(s) while the Move tool is active.
    pub(crate) fn begin_transform_drag(
        &mut self,
        point: (f64, f64),
        zoom: f64,
        cx: &Context<Self>,
    ) -> bool {
        self.cancel_zoom_animation();
        if self.begin_group_transform_drag(point, zoom, cx) {
            return true;
        }
        let Ok((_, layer)) = self.selected_layer_for_cursor(cx) else {
            return false;
        };
        let (frame_w, frame_h) = crate::app::transform_geometry::layer_frame_size(&layer);
        let Some(handle) = detect_press_handle(
            Point {
                x: point.0,
                y: point.1,
            },
            &layer.transform,
            frame_w,
            frame_h,
            zoom,
        ) else {
            return false;
        };
        let mode = mode_for_handle(handle);
        if !self.mode_is_allowed(mode, cx) {
            return false;
        }
        if !layer_answers_mode(&layer, mode) {
            return false;
        }
        let rotated_from_pin = handle == Handle::Rotate
            && crate::app::transform_geometry::press_on_rotate_pin(
                Point {
                    x: point.0,
                    y: point.1,
                },
                &layer.transform,
                frame_w,
                frame_h,
                zoom,
            );
        let lock_position = effective_lock_position(&layer);
        self.clear_queued_transform_drag_update();
        self.invalidate_transform_preview();
        self.transform_drag = Some(TransformDrag {
            layer_id: layer.id,
            start: layer.transform.clone(),
            width: frame_w,
            height: frame_h,
            mode,
            start_doc: Point {
                x: point.0,
                y: point.1,
            },
            lock_position,
            preview: layer.transform,
            snapped_x: false,
            snapped_y: false,
            rotated_from_pin,
            alt_duplicate_pending: false,
        });
        true
    }

    pub(crate) fn mark_active_transform_alt_duplicate(&mut self) {
        if let Some(drag) = self.transform_drag.as_mut() {
            drag.alt_duplicate_pending = true;
        }
        if let Some(drag) = self.group_transform_drag.as_mut() {
            drag.alt_duplicate_pending = true;
        }
    }

    /// The handle a press hits on the active frame: group frame or primary layer.
    pub(crate) fn active_frame_handle_at(
        &self,
        point: (f64, f64),
        zoom: f64,
        cx: &Context<Self>,
    ) -> Option<Handle> {
        if let Some((_, (x, y, width, height))) = self.group_members(cx) {
            let group_transform = Transform2D {
                x,
                y,
                scale_x: 1.0,
                scale_y: 1.0,
                rotation: 0.0,
                flip_h: false,
                flip_v: false,
            };
            return detect_press_handle(
                Point {
                    x: point.0,
                    y: point.1,
                },
                &group_transform,
                width,
                height,
                zoom,
            );
        }
        let (_, layer) = self.selected_layer_for_cursor(cx).ok()?;
        let (frame_w, frame_h) = crate::app::transform_geometry::layer_frame_size(&layer);
        detect_press_handle(
            Point {
                x: point.0,
                y: point.1,
            },
            &layer.transform,
            frame_w,
            frame_h,
            zoom,
        )
    }

    /// Whether the pointer sits on a resize/rotate handle the active frame would drag.
    pub(crate) fn active_frame_handle_owns(&self, point: (f64, f64), cx: &Context<Self>) -> bool {
        if !self.state.read(cx).show_transform_controls {
            return false;
        }
        let zoom = self
            .effective_camera()
            .map(|camera| f64::from(camera.zoom))
            .unwrap_or(1.0);
        let Some(handle) = self.active_frame_handle_at(point, zoom, cx) else {
            return false;
        };
        let mode = mode_for_handle(handle);
        if mode == TransformMode::Move || !self.mode_is_allowed(mode, cx) {
            return false;
        }
        if let Some((members, _)) = self.group_members(cx) {
            return members
                .iter()
                .any(|member| member_answers_mode(member, mode));
        }
        self.selected_layer_for_cursor(cx)
            .is_ok_and(|(_, layer)| layer_answers_mode(&layer, mode))
    }

    fn group_members(&self, cx: &Context<Self>) -> Option<(Vec<GroupMember>, LayerBounds)> {
        let doc_id = self.active_document.as_ref()?.doc_id.clone();
        let content = self
            .sessions
            .get(&doc_id)?
            .loaded_document()
            .content_snapshot();
        let state = self.state.read(cx);
        let selected_ids: Vec<String> = state
            .layers
            .iter()
            .filter(|row| state.selected_layers.contains(&row.id))
            .filter_map(|row| row.core_id.clone())
            .collect();
        if selected_ids.len() < 2 {
            return None;
        }
        let mut members = Vec::new();
        let mut min_x = f64::INFINITY;
        let mut min_y = f64::INFINITY;
        let mut max_x = f64::NEG_INFINITY;
        let mut max_y = f64::NEG_INFINITY;
        for id in selected_ids {
            let layer = content.layers.iter().find(|layer| layer.id == id)?;
            if !layer.visible {
                continue;
            }
            // The displayed group frame includes locked layers; edits skip them.
            let (frame_w, frame_h) = crate::app::transform_geometry::layer_frame_size(layer);
            let (x, y, w, h) =
                crate::app::transform_geometry::layer_aabb(&layer.transform, frame_w, frame_h);
            min_x = min_x.min(x);
            min_y = min_y.min(y);
            max_x = max_x.max(x + w);
            max_y = max_y.max(y + h);
            if layer.locked {
                continue;
            }
            members.push(GroupMember {
                id: layer.id.clone(),
                start: layer.transform.clone(),
                width: frame_w,
                height: frame_h,
                lock_position: effective_lock_position(layer),
                lock_rotation: effective_lock_rotation(layer),
                background: layer.is_background.unwrap_or(false),
            });
        }
        if members.is_empty() || !min_x.is_finite() || !min_y.is_finite() {
            return None;
        }
        Some((
            members,
            (
                min_x,
                min_y,
                (max_x - min_x).max(1.0),
                (max_y - min_y).max(1.0),
            ),
        ))
    }

    fn begin_group_transform_drag(
        &mut self,
        point: (f64, f64),
        zoom: f64,
        cx: &Context<Self>,
    ) -> bool {
        let Some((mut members, group_start)) = self.group_members(cx) else {
            return false;
        };
        let group_transform = Transform2D {
            x: group_start.0,
            y: group_start.1,
            scale_x: 1.0,
            scale_y: 1.0,
            rotation: 0.0,
            flip_h: false,
            flip_v: false,
        };
        let Some(handle) = detect_press_handle(
            Point {
                x: point.0,
                y: point.1,
            },
            &group_transform,
            group_start.2,
            group_start.3,
            zoom,
        ) else {
            return false;
        };
        let mode = mode_for_handle(handle);
        if !self.mode_is_allowed(mode, cx) {
            return false;
        }
        let rotated_from_pin = handle == Handle::Rotate
            && crate::app::transform_geometry::press_on_rotate_pin(
                Point {
                    x: point.0,
                    y: point.1,
                },
                &group_transform,
                group_start.2,
                group_start.3,
                zoom,
            );
        members.retain(|member| member_answers_mode(member, mode));
        if members.is_empty() {
            return false;
        }
        let previews = members
            .iter()
            .map(|member| (member.id.clone(), member.start.clone()))
            .collect();
        self.clear_queued_transform_drag_update();
        self.invalidate_transform_preview();
        self.group_transform_drag = Some(GroupTransformDrag {
            members,
            group_start,
            mode,
            start_doc: Point {
                x: point.0,
                y: point.1,
            },
            previews,
            snapped_x: false,
            snapped_y: false,
            rotated_from_pin,
            alt_duplicate_pending: false,
        });
        true
    }

    pub(crate) fn queue_transform_drag_update(
        &mut self,
        update: TransformDragUpdate,
        window: &mut gpui_kit::Window,
        cx: &mut Context<Self>,
    ) {
        if self.transform_drag_frame_pending {
            self.pending_transform_drag_update = Some(update);
            return;
        }

        // The first move of a frame applies now so the preview and HUD show on
        // the next render; later moves coalesce into one update.
        self.transform_drag_frame_pending = true;
        let generation = self.transform_drag_frame_generation;
        cx.on_next_frame(window, move |app, _, cx| {
            if app.transform_drag_frame_generation != generation {
                return;
            }
            app.flush_pending_transform_drag_update(cx);
        });
        self.update_transform_drag(
            update.point,
            update.screen,
            update.shift,
            update.alt,
            update.bypass_snap,
            cx,
        );
    }

    pub(crate) fn update_transform_drag_immediately(
        &mut self,
        update: TransformDragUpdate,
        cx: &mut Context<Self>,
    ) {
        self.pending_transform_drag_update = Some(update);
        self.flush_pending_transform_drag_update(cx);
    }

    pub(crate) fn flush_pending_transform_drag_update(&mut self, cx: &mut Context<Self>) {
        self.transform_drag_frame_pending = false;
        let Some(update) = self.pending_transform_drag_update.take() else {
            return;
        };
        self.update_transform_drag(
            update.point,
            update.screen,
            update.shift,
            update.alt,
            update.bypass_snap,
            cx,
        );
    }

    fn clear_queued_transform_drag_update(&mut self) {
        self.pending_transform_drag_update = None;
        self.transform_drag_frame_pending = false;
        self.transform_drag_frame_generation = self.transform_drag_frame_generation.wrapping_add(1);
    }

    /// Update the preview for one pointer move; true when the gesture consumed it.
    pub(crate) fn update_transform_drag(
        &mut self,
        point: (f64, f64),
        screen: (f32, f32),
        shift: bool,
        alt: bool,
        bypass_snap: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.group_transform_drag.is_some() {
            return self.update_group_transform_drag(point, screen, shift, alt, bypass_snap, cx);
        }
        let Some(drag) = self.transform_drag.clone() else {
            return false;
        };
        let doc = Point {
            x: point.0,
            y: point.1,
        };
        let mut constrained_axis = None;
        let mut next = match drag.mode {
            TransformMode::Move => {
                let (dx, dy) = constrained_move_delta(
                    doc.x - drag.start_doc.x,
                    doc.y - drag.start_doc.y,
                    shift,
                );
                let length = dx.hypot(dy);
                if shift && length > 0.0 {
                    constrained_axis = Some((dx / length, dy / length));
                }
                Transform2D {
                    x: drag.start.x + dx,
                    y: drag.start.y + dy,
                    ..drag.start.clone()
                }
            }
            TransformMode::Resize(handle) => {
                let is_area_text_side = !handle.is_corner()
                    && self.selected_layer(cx).is_ok_and(|(_, layer)| {
                        layer.layer_type == LayerType::Text
                            && layer.text_data.as_ref().is_some_and(|data| {
                                data.box_mode
                                    == photrez_core::document::layer_params::TextBoxMode::Area
                            })
                    });
                let aspect_lock = if is_area_text_side {
                    AspectLock::Free
                } else {
                    resize_aspect_lock(self.state.read(cx).constrain_ratio, shift)
                };
                apply_resize_handle(
                    &drag.start,
                    drag.width,
                    drag.height,
                    handle,
                    doc.x - drag.start_doc.x,
                    doc.y - drag.start_doc.y,
                    aspect_lock,
                    alt,
                )
            }
            TransformMode::Rotate => {
                let center = layer_center(&drag.start, drag.width, drag.height);
                let rotation =
                    apply_rotation_drag(center, drag.start_doc, doc, drag.start.rotation, shift);
                Transform2D {
                    rotation,
                    ..drag.start.clone()
                }
            }
        };
        // A position lock keeps X/Y through a resize; only the scale commits.
        if matches!(drag.mode, TransformMode::Resize(_)) && drag.lock_position {
            next.x = drag.start.x;
            next.y = drag.start.y;
        }
        // Area side handles resize one box axis; keep the preview box-only too.
        if let TransformMode::Resize(handle) = drag.mode
            && !handle.is_corner()
            && let Ok((_, layer)) = self.selected_layer(cx)
            && layer.layer_type == LayerType::Text
            && layer.text_data.as_ref().is_some_and(|data| {
                data.box_mode == photrez_core::document::layer_params::TextBoxMode::Area
            })
        {
            match handle {
                Handle::E | Handle::W => next.scale_y = drag.start.scale_y,
                Handle::N | Handle::S => next.scale_x = drag.start.scale_x,
                _ => {}
            }
        }
        self.snap_guides.clear();
        let mut snapped_x = false;
        let mut snapped_y = false;
        if !bypass_snap && self.state.read(cx).snap_enabled {
            let snap_targets = {
                let state = self.state.read(cx);
                SnapTargets {
                    layers: state.snap_to_layers,
                    canvas: state.snap_to_canvas,
                }
            };
            // Initial-fit zoom must not read as 1.0, or the magnet threshold
            // collapses on large canvases.
            let camera_zoom = self
                .effective_camera()
                .map(|camera| camera.zoom as f64)
                .unwrap_or(1.0);
            match drag.mode {
                TransformMode::Move => {
                    if let Some(outcome) = self.snap_offsets(
                        &drag.layer_id,
                        &next,
                        camera_zoom,
                        snap_targets,
                        (drag.snapped_x, drag.snapped_y),
                    ) {
                        let (dx, dy, guides, hit_x, hit_y) =
                            resolve_snap_outcome(outcome, constrained_axis);
                        next.x += dx;
                        next.y += dy;
                        self.snap_guides = guides;
                        snapped_x = hit_x;
                        snapped_y = hit_y;
                    }
                }
                TransformMode::Resize(handle) => {
                    let candidate_aabb =
                        crate::app::transform_geometry::layer_aabb(&next, drag.width, drag.height);
                    let probe = resize_snap_probe(candidate_aabb, handle, alt);
                    if let Some(outcome) = self.snap_bounds_offsets(
                        &[drag.layer_id.as_str()],
                        probe,
                        camera_zoom,
                        snap_targets,
                        (drag.snapped_x, drag.snapped_y),
                    ) {
                        let moves_x = matches!(
                            handle,
                            Handle::Nw
                                | Handle::W
                                | Handle::Sw
                                | Handle::Ne
                                | Handle::E
                                | Handle::Se
                        );
                        let moves_y = matches!(
                            handle,
                            Handle::Nw
                                | Handle::N
                                | Handle::Ne
                                | Handle::Sw
                                | Handle::S
                                | Handle::Se
                        );
                        let snap_dx = if moves_x { outcome.dx } else { 0.0 };
                        let snap_dy = if moves_y { outcome.dy } else { 0.0 };
                        let hit_x = moves_x && !outcome.x_guides.is_empty();
                        let hit_y = moves_y && !outcome.y_guides.is_empty();
                        if hit_x || hit_y {
                            let is_area_text_side = !handle.is_corner()
                                && self.selected_layer(cx).is_ok_and(|(_, layer)| {
                                    layer.layer_type == LayerType::Text
                                        && layer.text_data.as_ref().is_some_and(|data| {
                                            data.box_mode
                                                == photrez_core::document::layer_params::TextBoxMode::Area
                                        })
                                });
                            let aspect_lock = if is_area_text_side {
                                AspectLock::Free
                            } else {
                                resize_aspect_lock(self.state.read(cx).constrain_ratio, shift)
                            };
                            let (eff_dx, eff_dy) = resize_snapped_deltas(ResizeSnapInput {
                                handle,
                                aspect_lock,
                                size: (
                                    drag.width * drag.start.scale_x.abs(),
                                    drag.height * drag.start.scale_y.abs(),
                                ),
                                raw_delta: (doc.x - drag.start_doc.x, doc.y - drag.start_doc.y),
                                snap_delta: (snap_dx, snap_dy),
                                hits: (hit_x, hit_y),
                            });
                            next = apply_resize_handle(
                                &drag.start,
                                drag.width,
                                drag.height,
                                handle,
                                eff_dx,
                                eff_dy,
                                aspect_lock,
                                alt,
                            );
                            if drag.lock_position {
                                next.x = drag.start.x;
                                next.y = drag.start.y;
                            }
                            if is_area_text_side {
                                match handle {
                                    Handle::E | Handle::W => next.scale_y = drag.start.scale_y,
                                    Handle::N | Handle::S => next.scale_x = drag.start.scale_x,
                                    _ => {}
                                }
                            }
                            let mut guides = Vec::new();
                            if hit_x {
                                guides.extend(outcome.x_guides);
                            }
                            if hit_y {
                                guides.extend(outcome.y_guides);
                            }
                            self.snap_guides = guides;
                            snapped_x = hit_x;
                            snapped_y = hit_y;
                        }
                    }
                }
                TransformMode::Rotate => {}
            }
        }
        if let Some(state) = self.transform_drag.as_mut() {
            state.snapped_x = snapped_x;
            state.snapped_y = snapped_y;
            state.preview = next.clone();
        }
        let hud = match drag.mode {
            TransformMode::Move => crate::state::HudInfo {
                mode: crate::state::HudMode::Move,
                x: screen.0,
                y: screen.1,
                a: next.x - drag.start.x,
                b: next.y - drag.start.y,
                scale_percent: 0.0,
                snap: !self.snap_guides.is_empty(),
            },
            TransformMode::Resize(_) => crate::state::HudInfo {
                mode: crate::state::HudMode::Resize,
                x: screen.0,
                y: screen.1,
                a: drag.width * next.scale_x.abs(),
                b: drag.height * next.scale_y.abs(),
                scale_percent: next.scale_x.abs() * 100.0,
                snap: !self.snap_guides.is_empty(),
            },
            TransformMode::Rotate => crate::state::HudInfo {
                mode: crate::state::HudMode::Rotate,
                x: screen.0,
                y: screen.1,
                a: crate::app::transform_geometry::normalize_rotation(next.rotation),
                b: 0.0,
                scale_percent: 0.0,
                snap: shift,
            },
        };
        self.state.update(cx, |state, _| state.hud = Some(hud));
        if let Err(error) = self.preview_transform_single(&drag.layer_id, &drag.start, &next, cx) {
            self.set_status_error(Some(format!("Transform preview: {error}")), cx);
        }
        cx.notify();
        true
    }

    fn update_group_transform_drag(
        &mut self,
        point: (f64, f64),
        screen: (f32, f32),
        shift: bool,
        alt: bool,
        bypass_snap: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(drag) = self.group_transform_drag.clone() else {
            return false;
        };
        let doc = Point {
            x: point.0,
            y: point.1,
        };
        let (gx, gy, gw, gh) = drag.group_start;
        let group_center = Point {
            x: gx + gw / 2.0,
            y: gy + gh / 2.0,
        };
        let (move_dx, move_dy) =
            constrained_move_delta(doc.x - drag.start_doc.x, doc.y - drag.start_doc.y, shift);
        let constrained_axis = if shift {
            let length = move_dx.hypot(move_dy);
            (length > 0.0).then_some((move_dx / length, move_dy / length))
        } else {
            None
        };
        self.snap_guides.clear();
        let mut snapped_x = false;
        let mut snapped_y = false;
        let mut final_move_dx = move_dx;
        let mut final_move_dy = move_dy;
        if matches!(drag.mode, TransformMode::Move)
            && !bypass_snap
            && self.state.read(cx).snap_enabled
        {
            let snap_targets = {
                let state = self.state.read(cx);
                SnapTargets {
                    layers: state.snap_to_layers,
                    canvas: state.snap_to_canvas,
                }
            };
            let camera_zoom = self
                .effective_camera()
                .map(|camera| camera.zoom as f64)
                .unwrap_or(1.0);
            let excluded_ids: Vec<&str> = drag
                .members
                .iter()
                .map(|member| member.id.as_str())
                .collect();
            let movable_bounds = drag
                .members
                .iter()
                .map(|member| {
                    crate::app::transform_geometry::layer_aabb(
                        &member.start,
                        member.width,
                        member.height,
                    )
                })
                .reduce(|acc, item| {
                    let min_x = acc.0.min(item.0);
                    let min_y = acc.1.min(item.1);
                    let max_x = (acc.0 + acc.2).max(item.0 + item.2);
                    let max_y = (acc.1 + acc.3).max(item.1 + item.3);
                    (min_x, min_y, max_x - min_x, max_y - min_y)
                })
                .unwrap_or((gx, gy, gw, gh));
            let moved_group = (
                movable_bounds.0 + move_dx,
                movable_bounds.1 + move_dy,
                movable_bounds.2,
                movable_bounds.3,
            );
            if let Some(outcome) = self.snap_bounds_offsets(
                &excluded_ids,
                moved_group,
                camera_zoom,
                snap_targets,
                (drag.snapped_x, drag.snapped_y),
            ) {
                let (dx, dy, guides, hit_x, hit_y) =
                    resolve_snap_outcome(outcome, constrained_axis);
                final_move_dx += dx;
                final_move_dy += dy;
                self.snap_guides = guides;
                snapped_x = hit_x;
                snapped_y = hit_y;
            }
        }
        let mut previews: Vec<(String, Transform2D)> = match drag.mode {
            TransformMode::Move => {
                let (dx, dy) = (final_move_dx, final_move_dy);
                drag.members
                    .iter()
                    .map(|member| {
                        (
                            member.id.clone(),
                            Transform2D {
                                x: member.start.x + dx,
                                y: member.start.y + dy,
                                ..member.start.clone()
                            },
                        )
                    })
                    .collect()
            }
            TransformMode::Resize(handle) => {
                let group_transform = Transform2D {
                    x: gx,
                    y: gy,
                    scale_x: 1.0,
                    scale_y: 1.0,
                    rotation: 0.0,
                    flip_h: false,
                    flip_v: false,
                };
                let aspect_lock = resize_aspect_lock(self.state.read(cx).constrain_ratio, shift);
                let raw_dx = doc.x - drag.start_doc.x;
                let raw_dy = doc.y - drag.start_doc.y;
                let mut res = apply_resize_handle(
                    &group_transform,
                    gw,
                    gh,
                    handle,
                    raw_dx,
                    raw_dy,
                    aspect_lock,
                    alt,
                );
                if !bypass_snap && self.state.read(cx).snap_enabled {
                    let snap_targets = {
                        let state = self.state.read(cx);
                        SnapTargets {
                            layers: state.snap_to_layers,
                            canvas: state.snap_to_canvas,
                        }
                    };
                    let camera_zoom = self
                        .effective_camera()
                        .map(|camera| camera.zoom as f64)
                        .unwrap_or(1.0);
                    let excluded_ids: Vec<&str> = drag
                        .members
                        .iter()
                        .map(|member| member.id.as_str())
                        .collect();
                    let candidate_aabb =
                        (res.x, res.y, gw * res.scale_x.abs(), gh * res.scale_y.abs());
                    let probe = resize_snap_probe(candidate_aabb, handle, alt);
                    if let Some(outcome) = self.snap_bounds_offsets(
                        &excluded_ids,
                        probe,
                        camera_zoom,
                        snap_targets,
                        (drag.snapped_x, drag.snapped_y),
                    ) {
                        let moves_x = matches!(
                            handle,
                            Handle::Nw
                                | Handle::W
                                | Handle::Sw
                                | Handle::Ne
                                | Handle::E
                                | Handle::Se
                        );
                        let moves_y = matches!(
                            handle,
                            Handle::Nw
                                | Handle::N
                                | Handle::Ne
                                | Handle::Sw
                                | Handle::S
                                | Handle::Se
                        );
                        let snap_dx = if moves_x { outcome.dx } else { 0.0 };
                        let snap_dy = if moves_y { outcome.dy } else { 0.0 };
                        let hit_x = moves_x && !outcome.x_guides.is_empty();
                        let hit_y = moves_y && !outcome.y_guides.is_empty();
                        if hit_x || hit_y {
                            let (eff_dx, eff_dy) = resize_snapped_deltas(ResizeSnapInput {
                                handle,
                                aspect_lock,
                                size: (gw, gh),
                                raw_delta: (raw_dx, raw_dy),
                                snap_delta: (snap_dx, snap_dy),
                                hits: (hit_x, hit_y),
                            });
                            res = apply_resize_handle(
                                &group_transform,
                                gw,
                                gh,
                                handle,
                                eff_dx,
                                eff_dy,
                                aspect_lock,
                                alt,
                            );
                            let mut guides = Vec::new();
                            if hit_x {
                                guides.extend(outcome.x_guides);
                            }
                            if hit_y {
                                guides.extend(outcome.y_guides);
                            }
                            self.snap_guides = guides;
                            snapped_x = hit_x;
                            snapped_y = hit_y;
                        }
                    }
                }
                let factor_x = res.scale_x.abs();
                let factor_y = res.scale_y.abs();
                drag.members
                    .iter()
                    .map(|member| {
                        let relative_x = member.start.x - gx;
                        let relative_y = member.start.y - gy;
                        (
                            member.id.clone(),
                            Transform2D {
                                x: res.x + relative_x * factor_x,
                                y: res.y + relative_y * factor_y,
                                scale_x: member.start.scale_x * factor_x,
                                scale_y: member.start.scale_y * factor_y,
                                ..member.start.clone()
                            },
                        )
                    })
                    .collect()
            }
            TransformMode::Rotate => {
                let delta = apply_rotation_drag(group_center, drag.start_doc, doc, 0.0, shift);
                drag.members
                    .iter()
                    .map(|member| {
                        (
                            member.id.clone(),
                            rotated_member(member, group_center, delta),
                        )
                    })
                    .collect()
            }
        };
        // Position-locked members stay in Rotate and Resize, but x/y must not
        // change or core rejects the batch on pointer-up. Clamp the preview and
        // the commit to the start, mirroring core's transform_lock_violation.
        for (id, transform) in &mut previews {
            if let Some(member) = drag.members.iter().find(|member| &member.id == id)
                && member.lock_position
            {
                transform.x = member.start.x;
                transform.y = member.start.y;
            }
        }
        let hud = match drag.mode {
            TransformMode::Move => Some(crate::state::HudInfo {
                mode: crate::state::HudMode::Move,
                x: screen.0,
                y: screen.1,
                a: final_move_dx,
                b: final_move_dy,
                scale_percent: 0.0,
                snap: !self.snap_guides.is_empty(),
            }),
            TransformMode::Rotate => Some(crate::state::HudInfo {
                mode: crate::state::HudMode::Rotate,
                x: screen.0,
                y: screen.1,
                a: previews
                    .first()
                    .map(|(id, transform)| {
                        drag.members
                            .iter()
                            .find(|member| &member.id == id)
                            .map(|member| {
                                crate::app::transform_geometry::normalize_rotation(
                                    transform.rotation - member.start.rotation,
                                )
                            })
                            .unwrap_or(0.0)
                    })
                    .unwrap_or(0.0),
                b: 0.0,
                scale_percent: 0.0,
                snap: shift,
            }),
            TransformMode::Resize(_) => {
                let mut min_x = f64::INFINITY;
                let mut min_y = f64::INFINITY;
                let mut max_x = f64::NEG_INFINITY;
                let mut max_y = f64::NEG_INFINITY;
                for (id, transform) in &previews {
                    if let Some(member) = drag.members.iter().find(|member| &member.id == id) {
                        let (x, y, w, h) = crate::app::transform_geometry::layer_aabb(
                            transform,
                            member.width,
                            member.height,
                        );
                        min_x = min_x.min(x);
                        min_y = min_y.min(y);
                        max_x = max_x.max(x + w);
                        max_y = max_y.max(y + h);
                    }
                }
                (min_x.is_finite() && max_x.is_finite()).then(|| crate::state::HudInfo {
                    mode: crate::state::HudMode::Resize,
                    x: screen.0,
                    y: screen.1,
                    a: (max_x - min_x).max(0.0),
                    b: (max_y - min_y).max(0.0),
                    scale_percent: 0.0,
                    snap: !self.snap_guides.is_empty(),
                })
            }
        };
        if let Some(hud) = hud {
            self.state.update(cx, |state, _| state.hud = Some(hud));
        }
        if let Some(state) = self.group_transform_drag.as_mut() {
            state.snapped_x = snapped_x;
            state.snapped_y = snapped_y;
            state.previews = previews.clone();
        }
        if let Err(error) = self.preview_transform_group(&drag.members, &previews, cx) {
            self.set_status_error(Some(format!("Transform preview: {error}")), cx);
        }
        cx.notify();
        true
    }

    /// Snap offsets to the enabled target sets, with a wider release band on an
    /// axis that is already snapped.
    fn snap_offsets(
        &self,
        layer_id: &str,
        next: &Transform2D,
        zoom: f64,
        targets: SnapTargets,
        snapped: (bool, bool),
    ) -> Option<SnapOutcome> {
        let doc_id = self.active_document.as_ref()?.doc_id.clone();
        let content = self
            .sessions
            .get(&doc_id)?
            .loaded_document()
            .content_snapshot();
        let dragged = content.layers.iter().find(|layer| layer.id == layer_id)?;
        let (dragged_w, dragged_h) = crate::app::transform_geometry::layer_frame_size(dragged);
        let bounds = crate::app::transform_geometry::layer_aabb(next, dragged_w, dragged_h);
        self.snap_bounds_offsets(&[layer_id], bounds, zoom, targets, snapped)
    }

    fn snap_bounds_offsets(
        &self,
        excluded_ids: &[&str],
        moving_bounds: LayerBounds,
        zoom: f64,
        targets: SnapTargets,
        snapped: (bool, bool),
    ) -> Option<SnapOutcome> {
        let doc_id = self.active_document.as_ref()?.doc_id.clone();
        let content = self
            .sessions
            .get(&doc_id)?
            .loaded_document()
            .content_snapshot();
        let mut snap_rects = Vec::new();
        if targets.canvas {
            snap_rects.push(SnapRect {
                x: 0.0,
                y: 0.0,
                width: content.width,
                height: content.height,
                kind: SmartGuideKind::Canvas,
                priority: 2,
            });
        }
        if targets.layers {
            for layer in content.layers {
                if excluded_ids.contains(&layer.id.as_str()) || !layer.visible {
                    continue;
                }
                let (other_w, other_h) = crate::app::transform_geometry::layer_frame_size(layer);
                let (x, y, width, height) =
                    crate::app::transform_geometry::layer_aabb(&layer.transform, other_w, other_h);
                snap_rects.push(SnapRect {
                    x,
                    y,
                    width,
                    height,
                    kind: SmartGuideKind::Layer,
                    priority: 1,
                });
            }
        }
        let zoom = zoom.max(0.01);
        let capture = 9.5 / zoom;
        let release = 14.0 / zoom;
        let moving = SnapRect {
            x: moving_bounds.0,
            y: moving_bounds.1,
            width: moving_bounds.2,
            height: moving_bounds.3,
            kind: SmartGuideKind::Layer,
            priority: 0,
        };
        compute_smart_snap(
            moving,
            &snap_rects,
            if snapped.0 { release } else { capture },
            if snapped.1 { release } else { capture },
        )
    }

    /// Commit the previewed transform as one history entry.
    pub(crate) fn finish_transform_drag(&mut self, cx: &mut Context<Self>) -> bool {
        if self.transform_drag.is_some() || self.group_transform_drag.is_some() {
            self.clear_queued_transform_drag_update();
            self.invalidate_transform_preview();
        }
        self.state.update(cx, |state, _| state.hud = None);
        if let Some(drag) = self.group_transform_drag.take() {
            self.snap_guides.clear();
            let Ok(doc_id) = self.active_doc_id() else {
                return true;
            };
            let patches: Vec<photrez_core::protocol::TransformLayerEntry> = drag
                .previews
                .iter()
                .filter(|(id, transform)| {
                    drag.members.iter().any(|member| {
                        member.id == *id && !transforms_equal(&member.start, transform)
                    })
                })
                .map(
                    |(id, transform)| photrez_core::protocol::TransformLayerEntry {
                        id: id.clone(),
                        transform: patch_of(transform),
                    },
                )
                .collect();
            if patches.is_empty() {
                self.set_status_error(None, cx);
                cx.notify();
                return true;
            }
            if drag.alt_duplicate_pending {
                let source_ids = self.selected_core_ids(cx);
                let result = self.duplicate_selected_layer_id(cx).and_then(|_| {
                    let dup_ids = self.selected_core_ids(cx);
                    let id_map: std::collections::HashMap<String, String> =
                        source_ids.into_iter().zip(dup_ids).collect();
                    let dup_patches: Vec<photrez_core::protocol::TransformLayerEntry> = patches
                        .into_iter()
                        .filter_map(|mut entry| {
                            entry.id = id_map.get(&entry.id)?.clone();
                            Some(entry)
                        })
                        .collect();
                    self.apply_core_command(
                        &doc_id,
                        Command::GroupTransformLayers {
                            patches: dup_patches,
                        },
                        true,
                        cx,
                    )?;
                    if let Some(session) = self.sessions.get_mut(&doc_id) {
                        session
                            .loaded_document_mut()
                            .document
                            .coalesce_last_native_entry();
                    }
                    self.project_history(cx);
                    Ok(())
                });
                match result {
                    Ok(()) => self.set_status_error(None, cx),
                    Err(error) => self.set_status_error(Some(format!("Alt-copy: {error}")), cx),
                }
                cx.notify();
                return true;
            }
            let result = self.apply_core_command(
                &doc_id,
                Command::GroupTransformLayers { patches },
                true,
                cx,
            );
            match result {
                Ok(()) => self.set_status_error(None, cx),
                Err(error) => self.set_status_error(Some(format!("Transform: {error}")), cx),
            }
            cx.notify();
            return true;
        }
        let Some(drag) = self.transform_drag.take() else {
            return false;
        };
        self.snap_guides.clear();
        if transforms_equal(&drag.preview, &drag.start) {
            self.set_status_error(None, cx);
            cx.notify();
            return true;
        }
        // Direct text resizing grows glyphs (and the Area box) in one entry.
        if let TransformMode::Resize(handle) = drag.mode
            && let Ok((_, layer)) = self.selected_layer(cx)
            && layer.layer_type == LayerType::Text
            && (drag.start.scale_x.abs() - 1.0).abs() < 1e-6
            && (drag.start.scale_y.abs() - 1.0).abs() < 1e-6
            && layer.text_data.as_ref().is_some_and(|data| {
                handle.is_corner()
                    || data.box_mode == photrez_core::document::layer_params::TextBoxMode::Area
            })
        {
            let result = self.commit_text_handle_resize(&layer, handle, &drag, cx);
            match result {
                Ok(()) => self.set_status_error(None, cx),
                Err(error) => self.set_status_error(Some(format!("Text: {error}")), cx),
            }
            cx.notify();
            return true;
        }
        let Ok(doc_id) = self.active_doc_id() else {
            return true;
        };
        let transform = patch_of(&drag.preview);
        if drag.alt_duplicate_pending {
            let result = self.duplicate_selected_layer_id(cx).and_then(|new_id| {
                self.apply_core_command(
                    &doc_id,
                    Command::TransformLayer {
                        id: new_id,
                        transform,
                    },
                    true,
                    cx,
                )?;
                if let Some(session) = self.sessions.get_mut(&doc_id) {
                    session
                        .loaded_document_mut()
                        .document
                        .coalesce_last_native_entry();
                }
                self.project_history(cx);
                Ok(())
            });
            match result {
                Ok(()) => self.set_status_error(None, cx),
                Err(error) => {
                    self.set_status_error(Some(format!("Alt-copy: {error}")), cx);
                    let _ = self.refresh_after_edit(cx);
                }
            }
            cx.notify();
            return true;
        }
        let result = self.apply_core_command(
            &doc_id,
            Command::TransformLayer {
                id: drag.layer_id,
                transform,
            },
            true,
            cx,
        );
        match result {
            Ok(()) => self.set_status_error(None, cx),
            Err(error) => {
                self.set_status_error(Some(format!("Transform: {error}")), cx);
                let _ = self.refresh_after_edit(cx);
            }
        }
        cx.notify();
        true
    }

    /// Commit a text handle resize: corner handles scale the font (and the
    /// Area box), Area side handles resize the box only, scale stays 1.
    fn commit_text_handle_resize(
        &mut self,
        layer: &photrez_core::document::content::PtzLayer,
        handle: Handle,
        drag: &TransformDrag,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        use photrez_core::document::layer_params::TextBoxMode;
        let Some(mut data) = layer.text_data.clone() else {
            return Err("the selected text layer has no text data".to_string());
        };
        let ratio = |next: f64, start: f64| {
            if start.abs() <= f64::EPSILON {
                1.0
            } else {
                (next / start).abs()
            }
        };
        let scale_x = ratio(drag.preview.scale_x, drag.start.scale_x);
        let scale_y = ratio(drag.preview.scale_y, drag.start.scale_y);
        let area = data.box_mode == TextBoxMode::Area;
        if handle.is_corner() {
            let font_scale = ((scale_x + scale_y) / 2.0).max(0.01);
            data.font_size = (data.font_size * font_scale).clamp(1.0, 2000.0);
            if data.stroke.width > 0.0 {
                data.stroke.width = (data.stroke.width * font_scale).clamp(0.5, 200.0);
            }
            if area {
                data.box_width = (data.box_width * scale_x).max(1.0);
                data.box_height = (data.box_height * scale_y).max(1.0);
            }
        } else if area {
            match handle {
                Handle::E | Handle::W => data.box_width = (data.box_width * scale_x).max(1.0),
                Handle::N | Handle::S => data.box_height = (data.box_height * scale_y).max(1.0),
                _ => {}
            }
        }
        let doc_id = self.active_doc_id()?;
        self.apply_core_command(
            &doc_id,
            Command::SetTextGeometry {
                id: layer.id.clone(),
                text_data: data,
                transform: TransformPatch {
                    x: drag.preview.x,
                    y: drag.preview.y,
                    scale_x: 1.0,
                    scale_y: 1.0,
                    rotation: drag.preview.rotation,
                    flip_h: Some(drag.preview.flip_h),
                    flip_v: Some(drag.preview.flip_v),
                },
            },
            true,
            cx,
        )
    }

    /// Arrow-key nudge of the selected layer(s); rapid repeat bursts coalesce into one undo step.
    pub(crate) fn nudge_selected_layer(
        &mut self,
        dx: f64,
        dy: f64,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        const NUDGE_BURST_WINDOW: std::time::Duration = std::time::Duration::from_millis(400);
        let now = std::time::Instant::now();
        let selected_ids = self.selected_core_ids(cx);
        let (doc_id, target_ids, result) = if selected_ids.len() > 1 {
            let doc_id = self.active_doc_id()?;
            let content = self
                .sessions
                .get(&doc_id)
                .ok_or_else(|| "active session is missing".to_string())?
                .loaded_document()
                .content_snapshot();
            let transforms: Vec<photrez_core::protocol::TransformLayerEntry> = content
                .layers
                .iter()
                .filter(|layer| {
                    selected_ids.contains(&layer.id)
                        && !layer.locked
                        && !effective_lock_position(layer)
                })
                .map(|layer| photrez_core::protocol::TransformLayerEntry {
                    id: layer.id.clone(),
                    transform: TransformPatch {
                        x: layer.transform.x + dx,
                        y: layer.transform.y + dy,
                        scale_x: layer.transform.scale_x,
                        scale_y: layer.transform.scale_y,
                        rotation: layer.transform.rotation,
                        flip_h: Some(layer.transform.flip_h),
                        flip_v: Some(layer.transform.flip_v),
                    },
                })
                .collect();
            if transforms.is_empty() {
                return Ok(());
            }
            let ids: Vec<String> = transforms.iter().map(|entry| entry.id.clone()).collect();
            let res = self.apply_core_command(
                &doc_id,
                Command::GroupTransformLayers {
                    patches: transforms,
                },
                true,
                cx,
            );
            (doc_id, ids, res)
        } else {
            let (doc_id, layer) = self.selected_layer_for_cursor(cx)?;
            if layer.locked || effective_lock_position(&layer) {
                return Ok(());
            }
            let id = layer.id.clone();
            let res = self.apply_core_command(
                &doc_id,
                Command::TransformLayer {
                    id: layer.id,
                    transform: TransformPatch {
                        x: layer.transform.x + dx,
                        y: layer.transform.y + dy,
                        scale_x: layer.transform.scale_x,
                        scale_y: layer.transform.scale_y,
                        rotation: layer.transform.rotation,
                        flip_h: Some(layer.transform.flip_h),
                        flip_v: Some(layer.transform.flip_v),
                    },
                },
                true,
                cx,
            );
            (doc_id, vec![id], res)
        };
        result?;
        let new_version = self
            .sessions
            .get(&doc_id)
            .map(|session| session.loaded_document().document.history_version())
            .unwrap_or(0);
        let should_coalesce = self.move_nudge_burst.as_ref().is_some_and(
            |(last_time, last_doc, last_ids, last_version)| {
                now.duration_since(*last_time) <= NUDGE_BURST_WINDOW
                    && last_doc == &doc_id
                    && last_ids == &target_ids
                    && new_version == last_version.wrapping_add(1)
            },
        );
        if should_coalesce
            && let Some(session) = self.sessions.get_mut(&doc_id)
            && session
                .loaded_document_mut()
                .document
                .coalesce_last_native_entry()
        {
            self.project_history(cx);
        }
        self.move_nudge_burst = Some((now, doc_id, target_ids, new_version));
        Ok(())
    }

    /// True when an active drag targets `layer_id`; the live bridge uses this to
    /// drop a drag whose preview holds a pre-crop-fill placement.
    #[cfg(feature = "agent-bridge")]
    pub(crate) fn transform_drag_targets(&self, layer_id: &str) -> bool {
        self.transform_drag
            .as_ref()
            .is_some_and(|drag| drag.layer_id == layer_id)
            || self
                .group_transform_drag
                .as_ref()
                .is_some_and(|drag| drag.members.iter().any(|member| member.id == layer_id))
    }

    pub(crate) fn cancel_transform_drag(&mut self, cx: &mut Context<Self>) -> bool {
        self.cancel_transform_drag_inner(cx, true)
    }

    /// Cancel without a refresh: live-crop acceptance already scheduled one,
    /// and a second full refresh would invalidate the first composite.
    #[cfg(feature = "agent-bridge")]
    pub(crate) fn cancel_transform_drag_without_refresh(&mut self, cx: &mut Context<Self>) -> bool {
        self.cancel_transform_drag_inner(cx, false)
    }

    fn cancel_transform_drag_inner(&mut self, cx: &mut Context<Self>, refresh: bool) -> bool {
        self.clear_queued_transform_drag_update();
        self.invalidate_transform_preview();
        self.state.update(cx, |state, _| state.hud = None);
        if self.group_transform_drag.take().is_some() {
            self.snap_guides.clear();
            if refresh {
                let _ = self.refresh_after_edit(cx);
            }
            cx.notify();
            return true;
        }
        if self.transform_drag.take().is_none() {
            return false;
        }
        self.snap_guides.clear();
        if refresh {
            let _ = self.refresh_after_edit(cx);
        }
        cx.notify();
        true
    }
}

/// Project a Move delta onto the nearest horizontal, vertical or 45° axis.
fn constrained_move_delta(dx: f64, dy: f64, shift: bool) -> (f64, f64) {
    if !shift {
        return (dx, dy);
    }
    let step = std::f64::consts::FRAC_PI_4;
    let angle = (dy.atan2(dx) / step).round() * step;
    let (axis_x, axis_y) = (angle.cos(), angle.sin());
    let along = dx * axis_x + dy * axis_y;
    (axis_x * along, axis_y * along)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn member(x: f64, y: f64, size: f64) -> GroupMember {
        GroupMember {
            id: "member".to_string(),
            start: Transform2D {
                x,
                y,
                scale_x: 1.0,
                scale_y: 1.0,
                rotation: 0.0,
                flip_h: false,
                flip_v: false,
            },
            width: size,
            height: size,
            lock_position: false,
            lock_rotation: false,
            background: false,
        }
    }

    #[test]
    fn constrained_move_projects_onto_the_nearest_axis() {
        assert_eq!(constrained_move_delta(10.0, 2.0, false), (10.0, 2.0));
        let (dx, dy) = constrained_move_delta(10.0, 2.0, true);
        assert!((dx - 10.0).abs() < 1e-6 && dy.abs() < 1e-6, "{dx} {dy}");
        let (dx, dy) = constrained_move_delta(4.0, 10.0, true);
        assert!(dx.abs() < 1e-6 && (dy - 10.0).abs() < 1e-6, "{dx} {dy}");
        let (dx, dy) = constrained_move_delta(10.0, 8.0, true);
        assert!(
            (dx - 9.0).abs() < 1e-6 && (dy - 9.0).abs() < 1e-6,
            "{dx} {dy}"
        );
    }

    /// A quarter turn orbits the member centre, not its top-left corner.
    #[test]
    fn group_rotation_orbits_the_member_centre() {
        let member = member(100.0, 100.0, 100.0);
        let group_center = Point { x: 250.0, y: 150.0 };
        let rotated = rotated_member(&member, group_center, 90.0);
        let centre = (rotated.x + 50.0, rotated.y + 50.0);
        assert!((centre.0 - 250.0).abs() < 1e-6, "centre x {centre:?}");
        assert!((centre.1 - 50.0).abs() < 1e-6, "centre y {centre:?}");
        assert!((rotated.rotation - 90.0).abs() < 1e-6);
    }
}

#[cfg(test)]
mod snap_tests {
    use super::{SnapRect, compute_smart_snap};
    use crate::display::canvas_bridge::SmartGuideKind;

    fn layer_rect(x: f64, y: f64, width: f64, height: f64) -> SnapRect {
        SnapRect {
            x,
            y,
            width,
            height,
            kind: SmartGuideKind::Layer,
            priority: 1,
        }
    }

    /// Capture starts at 9.5 screen px; an axis already snapped holds to 14.
    #[test]
    fn snap_uses_a_wider_release_band_than_capture() {
        let targets = [layer_rect(100.0, 0.0, 20.0, 20.0)];
        // Right edge at 91 -> 9px from target left edge at 100.
        let near = compute_smart_snap(layer_rect(81.0, 200.0, 10.0, 10.0), &targets, 9.5, 9.5)
            .expect("within capture band");
        assert!((near.dx - 9.0).abs() < 1e-6);

        // Right edge at 88 -> 12px from target left edge: outside 9.5 capture, inside 14 release.
        assert!(
            compute_smart_snap(layer_rect(78.0, 200.0, 10.0, 10.0), &targets, 9.5, 9.5).is_none()
        );
        let held = compute_smart_snap(layer_rect(78.0, 200.0, 10.0, 10.0), &targets, 14.0, 14.0)
            .expect("within release band");
        assert!((held.dx - 12.0).abs() < 1e-6);

        // Right edge at 85 -> 15px: outside 14 release.
        assert!(
            compute_smart_snap(layer_rect(75.0, 200.0, 10.0, 10.0), &targets, 14.0, 14.0).is_none()
        );
    }

    #[test]
    fn horizontal_equal_spacing_snaps_all_three_placements() {
        // Static layers A=[0..40], B=[100..140] => gap = 60px
        let targets = [
            layer_rect(0.0, 100.0, 40.0, 40.0),
            layer_rect(100.0, 100.0, 40.0, 40.0),
        ];

        // Placement 1: A -> B -> M (ideal x = 140 + 60 = 200)
        let right = compute_smart_snap(layer_rect(197.0, 200.0, 40.0, 40.0), &targets, 8.0, 8.0)
            .expect("A->B->M snaps");
        assert!((right.dx - 3.0).abs() < 1e-6, "dx={}", right.dx);
        assert_eq!(right.x_guides.len(), 2);
        assert!(right.x_guides.iter().all(|g| g.kind == SmartGuideKind::Gap));
        assert_eq!(right.x_guides[0].label.as_deref(), Some("60px"));

        // Placement 2: M -> A -> B (ideal x = 0 - 40 - 60 = -100)
        let left = compute_smart_snap(layer_rect(-96.0, 200.0, 40.0, 40.0), &targets, 8.0, 8.0)
            .expect("M->A->B snaps");
        assert!((left.dx + 4.0).abs() < 1e-6, "dx={}", left.dx);
        assert_eq!(left.x_guides.len(), 2);
        assert_eq!(left.x_guides[0].label.as_deref(), Some("60px"));

        // Placement 3: A -> M -> B (moving width = 20, gap = 60 > 24, mid_gap = 20, ideal x = 40 + 20 = 60)
        let mid = compute_smart_snap(layer_rect(63.0, 200.0, 20.0, 40.0), &targets, 8.0, 8.0)
            .expect("A->M->B snaps");
        assert!((mid.dx + 3.0).abs() < 1e-6, "dx={}", mid.dx);
        assert_eq!(mid.x_guides.len(), 2);
        assert_eq!(mid.x_guides[0].label.as_deref(), Some("20px"));
    }

    #[test]
    fn vertical_equal_spacing_snaps_all_three_placements() {
        // Static layers A=[0..40], B=[100..140] on Y => gap = 60px
        let targets = [
            layer_rect(100.0, 0.0, 40.0, 40.0),
            layer_rect(100.0, 100.0, 40.0, 40.0),
        ];

        // Placement 1: A -> B -> M (ideal y = 200)
        let bottom = compute_smart_snap(layer_rect(250.0, 196.0, 40.0, 40.0), &targets, 8.0, 8.0)
            .expect("A->B->M vertical snaps");
        assert!((bottom.dy - 4.0).abs() < 1e-6, "dy={}", bottom.dy);
        assert_eq!(bottom.y_guides.len(), 2);
        assert!(
            bottom
                .y_guides
                .iter()
                .all(|g| g.kind == SmartGuideKind::Gap)
        );
        assert_eq!(bottom.y_guides[0].label.as_deref(), Some("60px"));

        // Placement 2: M -> A -> B (ideal y = -100)
        let top = compute_smart_snap(layer_rect(250.0, -97.0, 40.0, 40.0), &targets, 8.0, 8.0)
            .expect("M->A->B vertical snaps");
        assert!((top.dy + 3.0).abs() < 1e-6, "dy={}", top.dy);
        assert_eq!(top.y_guides.len(), 2);
        assert_eq!(top.y_guides[0].label.as_deref(), Some("60px"));

        // Placement 3: A -> M -> B (moving height = 20, mid_gap = 20, ideal y = 60)
        let mid = compute_smart_snap(layer_rect(250.0, 57.0, 40.0, 20.0), &targets, 8.0, 8.0)
            .expect("A->M->B vertical snaps");
        assert!((mid.dy - 3.0).abs() < 1e-6, "dy={}", mid.dy);
        assert_eq!(mid.y_guides.len(), 2);
        assert_eq!(mid.y_guides[0].label.as_deref(), Some("20px"));
    }
}
