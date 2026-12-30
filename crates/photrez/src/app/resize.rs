//! Resize Canvas dialog: unit-aware digit fields with Tab switching, an aspect
//! lock, and Enter applying the core `ResizeCanvas` command (document size
//! only). Escape closes an open unit list first, then cancels.

use gpui_kit::{ClipboardItem, Context, KeyDownEvent, Window};
use photrez_core::protocol::Command;

use crate::display::canvas_bridge::MAX_CANVAS_DIM;
use crate::state::{ResizeSession, ToastSeverity};
use crate::text_edit::{InputFilter, TextEditBuffer, TextEditOutcome};
use crate::units::DimensionUnit;

use super::App;

impl App {
    pub(crate) fn begin_resize_canvas(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let (width, height) = self.active_document_size()?;
        let width_px = width as u32;
        let height_px = height as u32;
        #[cfg(feature = "agent-bridge")]
        self.record_displaced_consent(cx);
        self.state.update(cx, |state, _| {
            state.open_select = None;
            state.resize_canvas = Some(ResizeSession {
                width_px,
                height_px,
                width: TextEditBuffer::new_selected(DimensionUnit::Px.format(width_px)),
                height: TextEditBuffer::new_selected(DimensionUnit::Px.format(height_px)),
                field: Some(0),
                unit: DimensionUnit::Px,
                aspect: f64::from(width_px) / f64::from(height_px.max(1)),
                aspect_locked: true,
                edited: None,
            });
            state.open_select = None;
            state.open_dialog(crate::state::DialogId::ResizeCanvas);
        });
        window.focus(&self.resize_focus, cx);
        cx.notify();
        Ok(())
    }

    pub(crate) fn set_resize_field(&mut self, field: u8, cx: &mut Context<Self>) {
        self.state.update(cx, |state, _| {
            if let Some(session) = state.resize_canvas.as_mut() {
                let next = field.min(1);
                if let Some(prev) = session.field
                    && prev != next
                {
                    commit_resize_field_value(session, prev);
                }
                session.field = Some(next);
                if next == 0 {
                    session.width.select_all();
                } else {
                    session.height.select_all();
                }
            }
        });
        cx.notify();
    }

    pub(crate) fn blur_resize_field(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(field) = self
            .state
            .read(cx)
            .resize_canvas
            .as_ref()
            .and_then(|session| session.field)
        else {
            return;
        };
        self.inline_text_mouse_up(cx);
        self.state.update(cx, |state, _| {
            if let Some(session) = state.resize_canvas.as_mut() {
                commit_resize_field_value(session, field);
                session.field = None;
            }
        });
        window.focus(&self.resize_focus, cx);
        cx.notify();
    }

    /// Points the session and the keyboard at one size field, so a pointer
    /// click and a Tab leave the same state behind.
    pub(crate) fn focus_resize_field(
        &mut self,
        field: u8,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let field = field.min(1);
        self.set_resize_field(field, cx);
        if let Some(handle) = self.state.read(cx).resize_field_focus(field) {
            window.focus(&handle, cx);
        }
    }

    /// The size field the keyboard points at, or `None` when focus is outside
    /// the dialog's fields.
    fn focused_resize_field(&self, window: &Window, cx: &gpui_kit::App) -> Option<u8> {
        let state = self.state.read(cx);
        (0..crate::state::AppState::RESIZE_FIELD_COUNT as u8).find(|index| {
            state
                .resize_field_focus(*index)
                .is_some_and(|handle| handle.is_focused(window))
        })
    }

    /// Re-displays both fields in `unit`, keeping the pixel values authoritative.
    pub(crate) fn set_resize_unit(&mut self, unit: DimensionUnit, cx: &mut Context<Self>) {
        self.state.update(cx, |state, _| {
            if let Some(session) = state.resize_canvas.as_mut() {
                if session.unit == unit {
                    return;
                }
                session.width_px =
                    text_to_px(&session.width, session.unit).unwrap_or(session.width_px);
                session.height_px =
                    text_to_px(&session.height, session.unit).unwrap_or(session.height_px);
                session.unit = unit;
                session
                    .width
                    .set_text_selected(unit.format(session.width_px));
                session
                    .height
                    .set_text_selected(unit.format(session.height_px));
            }
            state.open_select = None;
        });
        cx.notify();
    }

    pub(crate) fn toggle_resize_aspect_lock(&mut self, cx: &mut Context<Self>) {
        self.state.update(cx, |state, _| {
            if let Some(session) = state.resize_canvas.as_mut() {
                session.aspect_locked = !session.aspect_locked;
                if session.aspect_locked {
                    sync_linked_resize_field(
                        session,
                        session.edited.or(session.field).unwrap_or(0),
                    );
                }
            }
        });
        cx.notify();
    }

    pub(crate) fn cancel_resize_canvas(&mut self, cx: &mut Context<Self>) {
        self.state.update(cx, |state, _| {
            state.resize_canvas = None;
            state.active_dialog = None;
            state.open_select = None;
        });
        self.maybe_show_pending_bridge_consent(cx);
        cx.notify();
    }

    pub(crate) fn resize_key(
        &mut self,
        event: &KeyDownEvent,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let key = event.keystroke.key.as_str();
        // Tab is a real focus move, applied by the platform before this handler
        // runs, so the session follows the field that ended up focused.
        if let Some(focused) = self.focused_resize_field(window, cx) {
            let current = self
                .state
                .read(cx)
                .resize_canvas
                .as_ref()
                .and_then(|session| session.field);
            if current != Some(focused) {
                self.set_resize_field(focused, cx);
            }
        }
        match key {
            "escape" => {
                if matches!(
                    self.state.read(cx).open_select,
                    Some("resize-unit" | "resize-unit-h")
                ) {
                    self.state.update(cx, |state, _| state.open_select = None);
                    cx.notify();
                } else {
                    self.cancel_resize_canvas(cx);
                }
                true
            }
            "enter" => {
                let result = self.apply_resize_canvas(cx);
                match result {
                    Ok(()) => self.set_status_error(None, cx),
                    Err(error) => self.set_status_error(Some(format!("Resize: {error}")), cx),
                }
                true
            }
            _ => {
                let Some((Some(field), unit)) = self
                    .state
                    .read(cx)
                    .resize_canvas
                    .as_ref()
                    .map(|session| (session.field, session.unit))
                else {
                    return false;
                };
                let filter = InputFilter::Numeric {
                    allow_decimal: unit.accepts_decimal(),
                    allow_negative: false,
                    max_len: Some(if unit.accepts_decimal() { 8 } else { 5 }),
                };
                let outcome = self.state.update(cx, |state, _| {
                    let Some(session) = state.resize_canvas.as_mut() else {
                        return TextEditOutcome::Ignored;
                    };
                    let buffer = if field == 0 {
                        &mut session.width
                    } else {
                        &mut session.height
                    };
                    let outcome = buffer.handle_key(event, filter);
                    if matches!(outcome, TextEditOutcome::Changed | TextEditOutcome::Cut(_))
                        && text_to_px(buffer, session.unit).is_some()
                    {
                        session.edited = Some(field);
                        if session.aspect_locked {
                            sync_linked_resize_field(session, field);
                        }
                    }
                    outcome
                });
                match outcome {
                    TextEditOutcome::Ignored => false,
                    TextEditOutcome::Moved | TextEditOutcome::Changed => {
                        cx.notify();
                        true
                    }
                    TextEditOutcome::Copy(text) => {
                        cx.write_to_clipboard(ClipboardItem::new_string(text));
                        true
                    }
                    TextEditOutcome::Cut(text) => {
                        cx.write_to_clipboard(ClipboardItem::new_string(text));
                        cx.notify();
                        true
                    }
                    TextEditOutcome::Paste => {
                        if let Some(pasted) = cx.read_from_clipboard().and_then(|item| item.text())
                        {
                            self.state.update(cx, |state, _| {
                                if let Some(session) = state.resize_canvas.as_mut() {
                                    let buffer = if field == 0 {
                                        &mut session.width
                                    } else {
                                        &mut session.height
                                    };
                                    if buffer.insert_filtered(&pasted, filter)
                                        && text_to_px(buffer, session.unit).is_some()
                                    {
                                        session.edited = Some(field);
                                        if session.aspect_locked {
                                            sync_linked_resize_field(session, field);
                                        }
                                    }
                                }
                            });
                            cx.notify();
                        }
                        true
                    }
                }
            }
        }
    }

    pub(crate) fn apply_resize_canvas(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        let Some(session) = self.state.read(cx).resize_canvas.clone() else {
            return Ok(());
        };
        let mut width = text_to_px(&session.width, session.unit).unwrap_or(session.width_px);
        let mut height = text_to_px(&session.height, session.unit).unwrap_or(session.height_px);
        let mut clamped = width > MAX_CANVAS_DIM || height > MAX_CANVAS_DIM;
        width = width.min(MAX_CANVAS_DIM);
        height = height.min(MAX_CANVAS_DIM);
        if session.aspect_locked {
            // The field the user last typed into drives the linked dimension,
            // like a per-field commit.
            let linked = if session.edited == Some(1) {
                (f64::from(height) * session.aspect).round().max(1.0) as u32
            } else {
                (f64::from(width) / session.aspect).round().max(1.0) as u32
            };
            clamped |= linked > MAX_CANVAS_DIM;
            if session.edited == Some(1) {
                width = linked.clamp(1, MAX_CANVAS_DIM);
            } else {
                height = linked.clamp(1, MAX_CANVAS_DIM);
            }
        }
        if width == 0 || height == 0 {
            return Err("the dimensions must be positive".to_string());
        }
        if clamped {
            self.show_toast(
                format!("Maximum dimension is {MAX_CANVAS_DIM}px"),
                ToastSeverity::Warn,
                cx,
            );
        }
        let doc_id = self.active_doc_id()?;
        if !self.commit_text_before_io("Resize Canvas", cx) {
            return Ok(());
        }
        self.clear_brush_anchor();
        self.state.update(cx, |state, _| {
            crate::app::crop::reset_active_crop(state);
            state.resize_canvas = None;
            state.active_dialog = None;
            state.open_select = None;
        });
        let result = self.apply_core_command(
            &doc_id,
            Command::ResizeCanvas {
                width: f64::from(width),
                height: f64::from(height),
            },
            true,
            cx,
        );
        if let Some(document) = self.active_document.as_mut() {
            document.camera = None;
        }
        if result.is_ok() {
            self.refresh_smart_text_size(cx);
        }
        self.maybe_show_pending_bridge_consent(cx);
        cx.notify();
        result
    }

    #[cfg(test)]
    pub(crate) fn resize_fields_for_test(&self, cx: &gpui_kit::App) -> Option<(String, String)> {
        self.state.read(cx).resize_canvas.as_ref().map(|session| {
            (
                session.width.as_str().to_string(),
                session.height.as_str().to_string(),
            )
        })
    }
}

fn commit_resize_field_value(session: &mut ResizeSession, field: u8) {
    if field == 0 {
        if let Some(parsed) = text_to_px(&session.width, session.unit) {
            let clamped = parsed.clamp(1, MAX_CANVAS_DIM);
            session.width_px = clamped;
            session
                .width
                .set_text_selected(session.unit.format(clamped));
            if session.aspect_locked && session.edited == Some(0) {
                sync_linked_resize_field(session, 0);
            }
        } else {
            session
                .width
                .set_text_selected(session.unit.format(session.width_px));
            if session.aspect_locked && session.edited == Some(0) {
                let linked = (f64::from(session.width_px) / session.aspect)
                    .round()
                    .clamp(1.0, f64::from(MAX_CANVAS_DIM)) as u32;
                session.height_px = linked;
                session
                    .height
                    .set_text_selected(session.unit.format(linked));
            }
        }
    } else if let Some(parsed) = text_to_px(&session.height, session.unit) {
        let clamped = parsed.clamp(1, MAX_CANVAS_DIM);
        session.height_px = clamped;
        session
            .height
            .set_text_selected(session.unit.format(clamped));
        if session.aspect_locked && session.edited == Some(1) {
            sync_linked_resize_field(session, 1);
        }
    } else {
        session
            .height
            .set_text_selected(session.unit.format(session.height_px));
        if session.aspect_locked && session.edited == Some(1) {
            let linked = (f64::from(session.height_px) * session.aspect)
                .round()
                .clamp(1.0, f64::from(MAX_CANVAS_DIM)) as u32;
            session.width_px = linked;
            session.width.set_text_selected(session.unit.format(linked));
        }
    }
}

fn sync_linked_resize_field(session: &mut ResizeSession, edited_field: u8) {
    if edited_field == 1 {
        let Some(height) = text_to_px(&session.height, session.unit) else {
            return;
        };
        let height = height.min(MAX_CANVAS_DIM);
        let linked = (f64::from(height) * session.aspect)
            .round()
            .clamp(1.0, f64::from(MAX_CANVAS_DIM)) as u32;
        session.width_px = linked;
        session.width.set_text_end(session.unit.format(linked));
    } else {
        let Some(width) = text_to_px(&session.width, session.unit) else {
            return;
        };
        let width = width.min(MAX_CANVAS_DIM);
        let linked = (f64::from(width) / session.aspect)
            .round()
            .clamp(1.0, f64::from(MAX_CANVAS_DIM)) as u32;
        session.height_px = linked;
        session.height.set_text_end(session.unit.format(linked));
    }
}

/// Parses a field buffer in the session's current unit to whole pixels.
fn text_to_px(text: &str, unit: DimensionUnit) -> Option<u32> {
    let value: f64 = text.trim().parse().ok()?;
    if !value.is_finite() || value <= 0.0 {
        return None;
    }
    Some(unit.to_px(value))
}
