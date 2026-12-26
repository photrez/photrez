//! Rotating a live selection: capture, update, finish and cancel.

use super::*;

/// A live edit during the drag may have replaced the selection. Do not restore
/// the captured one over it; angle is part of the selection just like the rect.
fn selection_changed_during_drag(current: &SelectionState, captured: &SelectionState) -> bool {
    current.x != captured.x
        || current.y != captured.y
        || current.width != captured.width
        || current.height != captured.height
        || current.angle != captured.angle
        || current.shape != captured.shape
        || current.inverted != captured.inverted
}

impl App {
    /// Start a selection rotation when the press lands on the rotate pin.
    pub(super) fn selection_rotate_start(
        &mut self,
        point: (f64, f64),
        cx: &mut Context<Self>,
    ) -> bool {
        if self.state.read(cx).active_tool != ToolId::Selection || !self.selection_edit_mode {
            return false;
        }
        let Some(selection) = self.committed_selection() else {
            return false;
        };
        if selection.inverted.unwrap_or(false) {
            return false;
        }
        let zoom = self
            .effective_camera()
            .map(|camera| f64::from(camera.zoom))
            .unwrap_or(1.0);
        if !zoom.is_finite() || zoom <= 0.0 {
            return false;
        }
        if selection_handle_at(&selection, point, zoom)
            != Some(crate::app::transform_geometry::Handle::Rotate)
        {
            return false;
        }
        let center = crate::app::transform_geometry::Point {
            x: selection.x + selection.width / 2.0,
            y: selection.y + selection.height / 2.0,
        };
        let reference = crate::app::transform_geometry::angle_about(
            center,
            crate::app::transform_geometry::Point {
                x: point.0,
                y: point.1,
            },
        );
        self.selection_rotation_drag = Some(SelectionRotationDrag {
            selection: selection.clone(),
            start_angle: selection.angle,
            reference_angle: reference,
            preview_angle: selection.angle,
        });
        cx.notify();
        true
    }

    pub(super) fn selection_rotate_update(
        &mut self,
        point: (f64, f64),
        shift: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(mut drag) = self.selection_rotation_drag.clone() else {
            return;
        };
        let center = crate::app::transform_geometry::Point {
            x: drag.selection.x + drag.selection.width / 2.0,
            y: drag.selection.y + drag.selection.height / 2.0,
        };
        let current = crate::app::transform_geometry::angle_about(
            center,
            crate::app::transform_geometry::Point {
                x: point.0,
                y: point.1,
            },
        );
        let reference = drag.reference_angle;
        let mut angle = drag.start_angle + (current - reference);
        if shift {
            angle = (angle / 15.0).round() * 15.0;
        }
        drag.preview_angle = crate::app::transform_geometry::normalize_rotation(angle);
        self.selection_rotation_drag = Some(drag);
        cx.notify();
    }

    pub(super) fn selection_rotate_finish(&mut self, cx: &mut Context<Self>) {
        let Some(drag) = self.selection_rotation_drag.take() else {
            return;
        };
        // A clear (or any other edit) during the drag may have replaced the
        // selection. Do not restore the captured one over a newer selection.
        let selection_changed = self
            .committed_selection()
            .is_none_or(|current| selection_changed_during_drag(&current, &drag.selection));
        if selection_changed {
            cx.notify();
            return;
        }
        let selection = SelectionState {
            angle: drag.preview_angle,
            ..drag.selection.clone()
        };
        let result = self.active_doc_id().and_then(|doc_id| {
            self.apply_core_command(&doc_id, Command::SetSelection { selection }, false, cx)
        });
        if let Err(error) = result {
            self.show_action_error(error, cx);
        }
        cx.notify();
    }

    pub(crate) fn cancel_selection_rotation(&mut self, cx: &mut Context<Self>) {
        let rotated = self.selection_rotation_drag.take().is_some();
        let resized = self.selection_resize_drag.take().is_some();
        if rotated || resized {
            cx.notify();
        }
    }
}

/// The Ctrl+T handle under a document point: pin, corner and edge hit radii.
pub(crate) fn selection_handle_at(
    selection: &SelectionState,
    point: (f64, f64),
    zoom: f64,
) -> Option<crate::app::transform_geometry::Handle> {
    use crate::app::transform_geometry::{Handle, Point, rotate_point, selection_pin};
    let zoom = zoom.max(f64::EPSILON);
    let (top_mid, normal) = selection_pin(
        selection.x,
        selection.y,
        selection.width,
        selection.height,
        selection.angle,
    );
    let pin = (
        top_mid.x + normal.x * 24.0 / zoom,
        top_mid.y + normal.y * 24.0 / zoom,
    );
    if (point.0 - pin.0).hypot(point.1 - pin.1) <= 12.0 / zoom {
        return Some(Handle::Rotate);
    }
    let center = Point {
        x: selection.x + selection.width / 2.0,
        y: selection.y + selection.height / 2.0,
    };
    let local = rotate_point(
        Point {
            x: point.0,
            y: point.1,
        },
        center,
        -selection.angle,
    );
    let (left, top) = (selection.x, selection.y);
    let (right, bottom) = (left + selection.width, top + selection.height);
    let corners = [
        (Handle::Nw, left, top),
        (Handle::Ne, right, top),
        (Handle::Se, right, bottom),
        (Handle::Sw, left, bottom),
    ];
    for (handle, x, y) in corners {
        if (local.x - x).hypot(local.y - y) <= 8.0 / zoom {
            return Some(handle);
        }
    }
    let edges = [
        (Handle::N, (left + right) / 2.0, top),
        (Handle::E, right, (top + bottom) / 2.0),
        (Handle::S, (left + right) / 2.0, bottom),
        (Handle::W, left, (top + bottom) / 2.0),
    ];
    for (handle, x, y) in edges {
        if (local.x - x).hypot(local.y - y) <= 6.0 / zoom {
            return Some(handle);
        }
    }
    None
}

/// Resizes from the pointer delta in the selection's rotated frame, clamped to 1 px.
fn moved_selection(drag: &SelectionMoveDrag, doc_size: Option<(f64, f64)>) -> SelectionState {
    let mut x = drag.selection.x + drag.current_doc.0 - drag.start_doc.0;
    let mut y = drag.selection.y + drag.current_doc.1 - drag.start_doc.1;
    if let Some((doc_w, doc_h)) = doc_size {
        if doc_w > 1.0 {
            let min_x = -(drag.selection.width - 1.0).max(0.0);
            let max_x = (doc_w - 1.0).max(min_x);
            x = x.clamp(min_x, max_x);
        }
        if doc_h > 1.0 {
            let min_y = -(drag.selection.height - 1.0).max(0.0);
            let max_y = (doc_h - 1.0).max(min_y);
            y = y.clamp(min_y, max_y);
        }
    }
    SelectionState {
        x,
        y,
        ..drag.selection.clone()
    }
}

fn resized_selection(
    selection: &SelectionState,
    handle: crate::app::transform_geometry::Handle,
    start_point: (f64, f64),
    point: (f64, f64),
) -> SelectionState {
    use crate::app::transform_geometry::{Point, rotate_point};
    let center = Point {
        x: selection.x + selection.width / 2.0,
        y: selection.y + selection.height / 2.0,
    };
    let start_local = rotate_point(
        Point {
            x: start_point.0,
            y: start_point.1,
        },
        center,
        -selection.angle,
    );
    let local = rotate_point(
        Point {
            x: point.0,
            y: point.1,
        },
        center,
        -selection.angle,
    );
    let (dx, dy) = (local.x - start_local.x, local.y - start_local.y);
    let (mut left, mut top) = (selection.x, selection.y);
    let (mut right, mut bottom) = (left + selection.width, top + selection.height);
    if handle.contains_west() {
        left = (left + dx).min(right - 1.0);
    }
    if handle.contains_east() {
        right = (right + dx).max(left + 1.0);
    }
    if handle.contains_north() {
        top = (top + dy).min(bottom - 1.0);
    }
    if handle.contains_south() {
        bottom = (bottom + dy).max(top + 1.0);
    }
    let (width, height) = (right - left, bottom - top);
    let local_center = Point {
        x: (left + right) / 2.0,
        y: (top + bottom) / 2.0,
    };
    let moved_center = rotate_point(local_center, center, selection.angle);
    SelectionState {
        x: moved_center.x - width / 2.0,
        y: moved_center.y - height / 2.0,
        width,
        height,
        angle: selection.angle,
        shape: selection.shape.clone(),
        inverted: selection.inverted,
    }
}

impl App {
    /// Start translating a committed, non-inverted selection from a press inside it.
    pub(super) fn selection_move_start(
        &mut self,
        point: (f64, f64),
        cx: &mut Context<Self>,
    ) -> bool {
        if self.state.read(cx).active_tool != ToolId::Selection {
            return false;
        }
        let Some(selection) = self.committed_selection() else {
            return false;
        };
        if selection.inverted == Some(true)
            || !crate::app::selection::selection_contains(&selection, point.0, point.1)
        {
            return false;
        }
        self.selection_move_drag = Some(SelectionMoveDrag {
            start_doc: point,
            current_doc: point,
            selection,
            moved: false,
        });
        true
    }

    pub(super) fn selection_move_update(&mut self, point: (f64, f64), cx: &mut Context<Self>) {
        let doc_size = self.active_document_size().ok();
        let Some(drag) = self.selection_move_drag.as_mut() else {
            return;
        };
        drag.current_doc = point;
        drag.moved = drag.moved
            || (point.0 - drag.start_doc.0).abs() > 0.0
            || (point.1 - drag.start_doc.1).abs() > 0.0;
        let next = moved_selection(drag, doc_size);
        self.state.update(cx, |state, _| {
            state.selection_drag = Some(crate::state::SelectionDragPreview {
                rect: [next.x, next.y, next.width, next.height],
                angle: next.angle,
                ellipse: matches!(next.shape, Some(CoreSelectionShape::Ellipse)),
            });
        });
        cx.notify();
    }

    /// Release: one `SetSelection` for the whole translation, or nothing for a click.
    pub(super) fn selection_move_finish(&mut self, cx: &mut Context<Self>) {
        let Some(drag) = self.selection_move_drag.take() else {
            return;
        };
        self.state
            .update(cx, |state, _| state.selection_drag = None);
        if !drag.moved {
            cx.notify();
            return;
        }
        // A live edit (Ctrl+D, a tool switch) may have replaced the selection.
        let changed = self
            .committed_selection()
            .is_none_or(|current| selection_changed_during_drag(&current, &drag.selection));
        if changed {
            cx.notify();
            return;
        }
        let doc_size = self.active_document_size().ok();
        let next = moved_selection(&drag, doc_size);
        if let Err(error) = self.apply_selection_command(
            photrez_core::protocol::Command::SetSelection { selection: next },
            cx,
        ) {
            self.show_action_error(format!("Selection: {error}"), cx);
        }
        cx.notify();
    }

    /// Drop a live selection translation without committing it.
    pub(crate) fn cancel_selection_move(&mut self, cx: &mut Context<Self>) {
        if self.selection_move_drag.take().is_some() {
            self.state
                .update(cx, |state, _| state.selection_drag = None);
            cx.notify();
        }
    }

    /// Start a resize when the press lands on one of the eight Ctrl+T handles.
    pub(super) fn selection_resize_start(
        &mut self,
        point: (f64, f64),
        cx: &mut Context<Self>,
    ) -> bool {
        if self.state.read(cx).active_tool != ToolId::Selection || !self.selection_edit_mode {
            return false;
        }
        let Some(selection) = self.committed_selection() else {
            return false;
        };
        if selection.inverted.unwrap_or(false) {
            return false;
        }
        let zoom = self
            .effective_camera()
            .map(|camera| f64::from(camera.zoom))
            .unwrap_or(1.0);
        let Some(handle) = selection_handle_at(&selection, point, zoom)
            .filter(|handle| *handle != crate::app::transform_geometry::Handle::Rotate)
        else {
            return false;
        };
        self.selection_resize_drag = Some(SelectionResizeDrag {
            preview: selection.clone(),
            selection,
            handle,
            start_point: point,
        });
        cx.notify();
        true
    }

    pub(super) fn selection_resize_update(&mut self, point: (f64, f64), cx: &mut Context<Self>) {
        let Some(mut drag) = self.selection_resize_drag.clone() else {
            return;
        };
        drag.preview = resized_selection(&drag.selection, drag.handle, drag.start_point, point);
        self.selection_resize_drag = Some(drag);
        cx.notify();
    }

    pub(super) fn selection_resize_finish(&mut self, cx: &mut Context<Self>) {
        let Some(drag) = self.selection_resize_drag.take() else {
            return;
        };
        let selection_changed = self
            .committed_selection()
            .is_none_or(|current| selection_changed_during_drag(&current, &drag.selection));
        if selection_changed || drag.preview == drag.selection {
            cx.notify();
            return;
        }
        let result = self.active_doc_id().and_then(|doc_id| {
            self.apply_core_command(
                &doc_id,
                Command::SetSelection {
                    selection: drag.preview,
                },
                false,
                cx,
            )
        });
        if let Err(error) = result {
            self.show_action_error(error, cx);
        }
        cx.notify();
    }

    #[cfg(test)]
    pub(crate) fn selection_resize_preview_for_test(&self) -> Option<(f64, f64, f64, f64)> {
        self.selection_resize_drag.as_ref().map(|drag| {
            (
                drag.preview.x,
                drag.preview.y,
                drag.preview.width,
                drag.preview.height,
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::transform_geometry::{Handle, Point, rotate_point};

    fn rect(angle: f64) -> SelectionState {
        SelectionState {
            x: 10.0,
            y: 20.0,
            width: 30.0,
            height: 40.0,
            angle,
            shape: None,
            inverted: None,
        }
    }

    #[test]
    fn resize_anchors_the_opposite_corner_under_rotation() {
        let selection = rect(30.0);
        let center = Point {
            x: selection.x + selection.width / 2.0,
            y: selection.y + selection.height / 2.0,
        };
        let anchor = rotate_point(Point { x: 10.0, y: 20.0 }, center, 30.0);
        let grab = rotate_point(Point { x: 40.0, y: 60.0 }, center, 30.0);
        let pointer = rotate_point(Point { x: 60.0, y: 80.0 }, center, 30.0);

        let resized = resized_selection(
            &selection,
            Handle::Se,
            (grab.x, grab.y),
            (pointer.x, pointer.y),
        );
        let new_center = Point {
            x: resized.x + resized.width / 2.0,
            y: resized.y + resized.height / 2.0,
        };
        let moved_anchor = rotate_point(
            Point {
                x: resized.x,
                y: resized.y,
            },
            new_center,
            30.0,
        );

        assert!((moved_anchor.x - anchor.x).abs() < 1e-6, "{moved_anchor:?}");
        assert!((moved_anchor.y - anchor.y).abs() < 1e-6, "{moved_anchor:?}");
        assert!((resized.width - 50.0).abs() < 1e-6);
        assert!((resized.height - 60.0).abs() < 1e-6);
        assert_eq!(resized.angle, 30.0);
    }

    #[test]
    fn resize_clamps_both_dimensions_to_one_pixel() {
        let resized = resized_selection(&rect(0.0), Handle::Se, (40.0, 60.0), (0.0, 0.0));
        assert_eq!(resized.width, 1.0);
        assert_eq!(resized.height, 1.0);
    }

    #[test]
    fn an_off_center_grab_without_movement_keeps_the_selection() {
        let selection = rect(0.0);
        let resized = resized_selection(&selection, Handle::Se, (43.0, 60.0), (43.0, 60.0));
        assert_eq!(resized.width, selection.width);
        assert_eq!(resized.height, selection.height);
    }

    #[test]
    fn handle_hit_test_respects_rotation_and_zoom() {
        let selection = SelectionState {
            x: 0.0,
            y: 0.0,
            width: 100.0,
            height: 50.0,
            angle: 90.0,
            shape: None,
            inverted: None,
        };
        let center = Point { x: 50.0, y: 25.0 };
        let corner = rotate_point(Point { x: 100.0, y: 0.0 }, center, 90.0);

        assert_eq!(
            selection_handle_at(&selection, (corner.x, corner.y), 1.0),
            Some(Handle::Ne)
        );
        assert_eq!(
            selection_handle_at(&selection, (corner.x + 12.0, corner.y), 1.0),
            None
        );
        assert_eq!(
            selection_handle_at(&selection, (corner.x + 12.0, corner.y), 0.5),
            Some(Handle::Ne),
            "a smaller zoom widens the doc-space hit radius"
        );
    }

    #[test]
    fn angle_only_live_edit_blocks_the_rotation_preview() {
        // An angle-only live edit must block the preview, not be overwritten.
        let captured = SelectionState {
            x: 0.0,
            y: 0.0,
            width: 10.0,
            height: 20.0,
            angle: 0.0,
            shape: None,
            inverted: None,
        };
        let angle_only = SelectionState {
            angle: 45.0,
            ..captured.clone()
        };
        assert!(selection_changed_during_drag(&angle_only, &captured));
        assert!(!selection_changed_during_drag(&captured, &captured));
    }
}
