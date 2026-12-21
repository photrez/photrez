//! Shared drag state for in-app dialogs: grab the titlebar, move the panel
//! within the window frame. Positions are kept for the process lifetime only,
//! matching the session-level feel of desktop editing applications.

#![allow(clippy::missing_const_for_thread_local)] // Clippy 1.98 still flags const { ... } thread_local initializers

use std::cell::RefCell;

use gpui_kit::{Point, Size, point};

use crate::state::DialogId;

const SLOT_COUNT: usize = 12;

/// The color picker panel reuses the dialog drag state under its own slot.
pub(crate) const COLOR_PICKER_SLOT: usize = 10;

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
        DialogId::Print => 6,
        DialogId::Rename => 7,
        DialogId::ResizeCanvas => 8,
        #[cfg(feature = "agent-bridge")]
        DialogId::AgentConsent => 9,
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
    let Some(session) = DRAG_SESSION.with(|session| *session.borrow()) else {
        return false;
    };
    let (limit_x, limit_y) = offset_limit(viewport);
    let delta = point(position.x - session.grab.x, position.y - session.grab.y);
    let offset = (
        clamp(session.origin_offset.0 + f32::from(delta.x), limit_x),
        clamp(session.origin_offset.1 + f32::from(delta.y), limit_y),
    );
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
    let min_x = -base.0;
    let min_y = -base.1;
    let max_x = ((f32::from(viewport.width) - min_visible.0).max(0.0) - base.0).max(min_x);
    let max_y = ((f32::from(viewport.height) - min_visible.1).max(0.0) - base.1).max(min_y);
    let desired = (
        session.origin_offset.0 + f32::from(delta.x),
        session.origin_offset.1 + f32::from(delta.y),
    );
    let offset = (desired.0.clamp(min_x, max_x), desired.1.clamp(min_y, max_y));
    if offset != desired {
        // Re-anchor at the edge: dropping the overshoot keeps the next move
        // tracking the pointer 1:1 instead of crossing a dead zone first.
        session.origin_offset = offset;
        session.grab = position;
        DRAG_SESSION.with(|slot| *slot.borrow_mut() = Some(session));
    }
    store(session, offset)
}

pub(crate) fn end_drag() -> bool {
    DRAG_SESSION.with(|session| session.borrow_mut().take().is_some())
}

/// Whether a drag is in flight, so window-level move handlers ignore a hover.
pub(crate) fn dragging() -> bool {
    DRAG_SESSION.with(|session| session.borrow().is_some())
}
