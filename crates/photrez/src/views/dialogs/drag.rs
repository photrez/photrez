//! Shared drag state for in-app dialogs: grab the titlebar, move the panel
//! within the window frame. Positions are kept for the process lifetime only,
//! matching the session-level feel of desktop editing applications.

#![allow(clippy::missing_const_for_thread_local)] // Clippy 1.98 still flags const { ... } thread_local initializers

use std::cell::RefCell;

use gpui_kit::{Point, Size, point};

use crate::state::DialogId;

const SLOT_COUNT: usize = 14;

/// The color picker panel reuses the dialog drag state under its own slot.
pub(crate) const COLOR_PICKER_SLOT: usize = 9;

thread_local! {
    static DIALOG_OFFSETS: RefCell<[(f32, f32); SLOT_COUNT]> =
        const { RefCell::new([(0.0, 0.0); SLOT_COUNT]) };
    static DRAG_SESSION: RefCell<Option<DragSession>> = const { RefCell::new(None) };
}

#[derive(Clone, Copy)]
struct DragSession {
    slot: usize,
    grab: Point<gpui_kit::Pixels>,
    origin_offset: (f32, f32),
}

fn slot(dialog: DialogId) -> usize {
    match dialog {
        DialogId::NewDocument => 0,
        DialogId::Settings => 1,
        DialogId::About => 2,
        DialogId::DirtyClose => 3,
        DialogId::Recovery => 4,
        DialogId::Export => 5,
        DialogId::SaveFlattenConfirm => 10,
        DialogId::SaveQuality => 11,
        DialogId::PaintAdjustmentPrompt => 12,
        DialogId::RasterizeLayerPrompt => 13,
        DialogId::Print => 6,
        DialogId::ResizeCanvas => 7,
        #[cfg(feature = "agent-bridge")]
        DialogId::AgentConsent => 8,
    }
}

pub(super) fn offset(dialog: DialogId) -> (f32, f32) {
    offset_at(slot(dialog))
}

pub(crate) fn offset_at(slot: usize) -> (f32, f32) {
    DIALOG_OFFSETS.with(|offsets| offsets.borrow()[slot])
}

/// Per-axis room to shift the centred panel while keeping a grabbable part
/// of it inside the window. Using the shorter viewport edge for both axes
/// starved horizontal drag on wide (maximized) windows.
pub(crate) fn offset_limit(viewport: Size<gpui_kit::Pixels>) -> (f32, f32) {
    (
        (f32::from(viewport.width) / 2.0 - 48.0).max(0.0),
        (f32::from(viewport.height) / 2.0 - 48.0).max(0.0),
    )
}

pub(super) fn start_drag(dialog: DialogId, grab: Point<gpui_kit::Pixels>) {
    start_drag_at(slot(dialog), grab);
}

pub(crate) fn start_drag_at(slot: usize, grab: Point<gpui_kit::Pixels>) {
    let origin_offset = DIALOG_OFFSETS.with(|offsets| offsets.borrow()[slot]);
    DRAG_SESSION.with(|session| {
        *session.borrow_mut() = Some(DragSession {
            slot,
            grab,
            origin_offset,
        })
    });
}

fn clamp(value: f32, limit: f32) -> f32 {
    value.clamp(-limit, limit)
}

fn store(session: DragSession, offset: (f32, f32)) -> bool {
    DIALOG_OFFSETS.with(|offsets| {
        let mut offsets = offsets.borrow_mut();
        let changed = offsets[session.slot] != offset;
        offsets[session.slot] = offset;
        changed
    })
}

pub(crate) fn drag_move(
    position: Point<gpui_kit::Pixels>,
    viewport: Size<gpui_kit::Pixels>,
) -> bool {
    let Some(mut session) = DRAG_SESSION.with(|session| *session.borrow()) else {
        return false;
    };
    let (limit_x, limit_y) = offset_limit(viewport);
    let (limit_x, limit_y) = (limit_x.floor(), limit_y.floor());
    let delta = point(position.x - session.grab.x, position.y - session.grab.y);
    let desired = (
        (session.origin_offset.0 + f32::from(delta.x)).round(),
        (session.origin_offset.1 + f32::from(delta.y)).round(),
    );
    let offset = (clamp(desired.0, limit_x), clamp(desired.1, limit_y));
    if offset.0 != desired.0 {
        session.origin_offset.0 = offset.0;
        session.grab.x = position.x;
    }
    if offset.1 != desired.1 {
        session.origin_offset.1 = offset.1;
        session.grab.y = position.y;
    }
    if offset != desired {
        DRAG_SESSION.with(|slot| *slot.borrow_mut() = Some(session));
    }
    store(session, offset)
}

/// Drags a panel from `base`, keeping `min_visible` on screen without a dead zone.
pub(crate) fn drag_move_within(
    position: Point<gpui_kit::Pixels>,
    viewport: Size<gpui_kit::Pixels>,
    base: (f32, f32),
    min_visible: (f32, f32),
) -> bool {
    let Some(mut session) = DRAG_SESSION.with(|session| *session.borrow()) else {
        return false;
    };
    let delta = point(position.x - session.grab.x, position.y - session.grab.y);
    let min_x = (-base.0).ceil();
    let min_y = (-base.1).ceil();
    let max_x = ((f32::from(viewport.width) - min_visible.0).max(0.0) - base.0)
        .floor()
        .max(min_x);
    let max_y = ((f32::from(viewport.height) - min_visible.1).max(0.0) - base.1)
        .floor()
        .max(min_y);
    let desired = (
        (session.origin_offset.0 + f32::from(delta.x)).round(),
        (session.origin_offset.1 + f32::from(delta.y)).round(),
    );
    let offset = (desired.0.clamp(min_x, max_x), desired.1.clamp(min_y, max_y));
    if offset.0 != desired.0 {
        session.origin_offset.0 = offset.0;
        session.grab.x = position.x;
    }
    if offset.1 != desired.1 {
        session.origin_offset.1 = offset.1;
        session.grab.y = position.y;
    }
    if offset != desired {
        DRAG_SESSION.with(|slot| *slot.borrow_mut() = Some(session));
    }
    store(session, offset)
}

pub(super) fn reset_offset(dialog: DialogId) -> bool {
    reset_offset_at(slot(dialog))
}

pub(crate) fn reset_offset_at(slot: usize) -> bool {
    end_drag();
    DIALOG_OFFSETS.with(|offsets| {
        let mut offsets = offsets.borrow_mut();
        let changed = offsets[slot] != (0.0, 0.0);
        offsets[slot] = (0.0, 0.0);
        changed
    })
}

pub(crate) fn end_drag() -> bool {
    DRAG_SESSION.with(|session| session.borrow_mut().take().is_some())
}

/// Whether a drag is in flight, so window-level move handlers ignore a hover.
pub(crate) fn dragging() -> bool {
    DRAG_SESSION.with(|session| session.borrow().is_some())
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{px, size};

    #[test]
    fn drag_move_reanchors_at_edge_without_dead_zone() {
        let viewport = size(px(800.0), px(600.0));
        reset_offset(DialogId::Settings);
        start_drag(DialogId::Settings, point(px(400.0), px(300.0)));
        drag_move(point(px(900.0), px(300.0)), viewport);
        assert_eq!(offset(DialogId::Settings), (352.0, 0.0));
        drag_move(point(px(890.0), px(300.0)), viewport);
        assert_eq!(offset(DialogId::Settings), (342.0, 0.0));
        reset_offset(DialogId::Settings);
    }

    #[test]
    fn drag_move_snaps_offsets_to_integer_pixels_and_resets() {
        let viewport = size(px(1200.0), px(800.0));
        reset_offset(DialogId::Export);
        start_drag(DialogId::Export, point(px(500.0), px(400.0)));
        drag_move(point(px(510.4), px(392.4)), viewport);
        assert_eq!(offset(DialogId::Export), (10.0, -8.0));
        assert!(reset_offset(DialogId::Export));
        assert_eq!(offset(DialogId::Export), (0.0, 0.0));
    }
}
