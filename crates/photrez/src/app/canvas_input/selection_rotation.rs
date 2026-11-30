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
        bounds: &Rc<Cell<Option<Bounds<Pixels>>>>,
        doc_size: (u32, u32),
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
        let scale = display_scale(bounds, doc_size, self.active_camera());
        if !scale.is_finite() || scale <= 0.0 {
            return false;
        }
        let (top_mid, normal) = crate::app::transform_geometry::selection_pin(
            selection.x,
            selection.y,
            selection.width,
            selection.height,
            selection.angle,
        );
        let pin = (
            top_mid.x + normal.x * 24.0 / scale,
            top_mid.y + normal.y * 24.0 / scale,
        );
        let (dx, dy) = (point.0 - pin.0, point.1 - pin.1);
        if (dx * dx + dy * dy).sqrt() > 12.0 / scale {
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
            self.set_status_error(Some(error), cx);
        }
        cx.notify();
    }

    pub(super) fn cancel_selection_rotation(&mut self, cx: &mut Context<Self>) {
        if self.selection_rotation_drag.take().is_some() {
            cx.notify();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn angle_only_live_edit_blocks_the_rotation_preview() {
        // RED before fix: the change check ignored angle, so a live set_selection
        // that only changed angle during an active drag was silently overwritten
        // by preview_angle on finish.
        // GREEN: angle is compared, and an unchanged selection still accepts the
        // preview angle.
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
