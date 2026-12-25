//! Paint-colour picker: the tool rail's swatches open it, the SV/hue surfaces
//! and the hex field edit the live paint colour, and Cancel restores the
//! colour the picker opened on.
//!
//! `fg_color` / `bg_color` feed the brush tip, shapes, text and the
//! eyedropper, so those targets need no document command. The text bar's
//! swatch is the exception: with a text layer selected the picker edits that
//! layer's colour through the same history command the bar's other controls
//! use; in draw mode it falls back to the paint foreground.

use gpui_kit::{ClipboardItem, Context, KeyDownEvent, Window};

use crate::palette::{hsv_to_rgb, parse_hex, rgb_to_hsv, to_hex};
use crate::state::{ColorPickerSession, ColorTarget, PickerArea};
use crate::text_edit::{InputFilter, TextEditBuffer, TextEditOutcome};

use super::App;

#[derive(Clone, PartialEq, Debug, Default, gpui_kit::Action)]
#[action(namespace = photrez, no_json)]
pub(crate) struct SwapColorsAction;

#[derive(Clone, PartialEq, Debug, Default, gpui_kit::Action)]
#[action(namespace = photrez, no_json)]
pub(crate) struct ResetColorsAction;

impl App {
    pub(crate) fn release_color_picker_pointer(&mut self, window: &mut Window) {
        let Some((_, hitbox)) = self.color_picker_capture.take() else {
            return;
        };
        if window.captured_hitbox() == Some(hitbox) {
            window.release_pointer();
        }
    }

    pub(crate) fn cancel_color_picker_for_document_change(&mut self, cx: &mut Context<Self>) {
        let session = self.state.update(cx, |state, _| state.color_picker.take());
        if let Some(session) = session {
            self.revert_color(session, cx);
        }
    }

    pub(crate) fn current_color(&self, target: ColorTarget, cx: &Context<Self>) -> [u8; 4] {
        let state = self.state.read(cx);
        match target {
            ColorTarget::Foreground => state.fg_color,
            ColorTarget::Background => state.bg_color,
            ColorTarget::Text => state.selected_text_color.unwrap_or(state.fg_color),
            ColorTarget::TextStroke => state
                .selected_text_stroke_color
                .unwrap_or(state.text_stroke_color),
            ColorTarget::ShapeStroke => state
                .selected_shape
                .as_ref()
                .and_then(|shape| parse_hex(&shape.stroke.color))
                .unwrap_or(state.shape_stroke_color),
            ColorTarget::ShapeFill => state
                .selected_shape
                .as_ref()
                .and_then(|shape| parse_hex(&shape.fill.color))
                .unwrap_or(state.fg_color),
        }
    }

    pub(crate) fn open_color_picker(
        &mut self,
        target: ColorTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.release_color_picker_pointer(window);
        if self.color_target_locked(target, cx) {
            self.set_status_error(Some("Color: the selected layer is locked".into()), cx);
            return;
        }
        let original = self.current_color(target, cx);
        self.state.update(cx, |state, _| {
            state.color_picker = Some(ColorPickerSession {
                target,
                hsv: rgb_to_hsv(original),
                original,
                hex: TextEditBuffer::new_selected(to_hex(original)),
                preview: None,
                last_committed: None,
            });
        });
        window.focus(&self.picker_focus, cx);
        cx.notify();
    }

    /// Dismisses the picker. `commit == false` puts the opening colour back:
    /// the picker applies live and reverts on cancel.
    pub(crate) fn close_color_picker(
        &mut self,
        commit: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.release_color_picker_pointer(window);
        let Some(session) = self.state.read(cx).color_picker.clone() else {
            window.focus(&self.canvas_focus_handle, cx);
            return;
        };
        self.state.update(cx, |state, _| state.color_picker = None);
        if !commit {
            self.revert_color(session, cx);
        }
        window.focus(&self.canvas_focus_handle, cx);
        cx.notify();
    }

    /// Put the opening colour back after Cancel.
    fn revert_color(&mut self, session: ColorPickerSession, cx: &mut Context<Self>) {
        if session.last_committed.is_some() {
            self.apply_color(session.target, session.original, true, cx);
        } else if session.preview.is_some() {
            self.preview_color(session.target, session.original, cx);
        }
    }

    /// Pointer position in `0..=1` inside the surface it was dragged on.
    pub(crate) fn pick_color_at(
        &mut self,
        area: PickerArea,
        x: f32,
        y: f32,
        cx: &mut Context<Self>,
    ) {
        if self.state.read(cx).color_picker.is_none() {
            return;
        }
        let (x, y) = (x.clamp(0.0, 1.0), y.clamp(0.0, 1.0));
        self.state.update(cx, |state, _| {
            if let Some(session) = state.color_picker.as_mut() {
                match area {
                    PickerArea::Sv => {
                        session.hsv.s = x;
                        session.hsv.v = 1.0 - y;
                    }
                    PickerArea::Hue => session.hsv.h = y * 360.0,
                }
                let color = hsv_to_rgb(session.hsv);
                session.hex.set_text_selected(to_hex(color));
                session.preview = Some(color);
            }
        });
        let Some(session) = self.state.read(cx).color_picker.clone() else {
            return;
        };
        if let Some(color) = session.preview {
            self.preview_color(session.target, color, cx);
        }
    }

    /// The colour a drag would commit, written to core once when it ends.
    pub(crate) fn finish_color_picker_drag(&mut self, cx: &mut Context<Self>) {
        let Some((target, preview)) = self.state.update(cx, |state, _| {
            state
                .color_picker
                .as_mut()
                .and_then(|session| session.preview.take().map(|color| (session.target, color)))
        }) else {
            return;
        };
        self.state.update(cx, |state, _| {
            if let Some(session) = state.color_picker.as_mut() {
                session.last_committed = Some(preview);
            }
        });
        self.apply_color(target, preview, true, cx);
    }

    /// Paint the drag colour into derived UI state only: no core history.
    fn preview_color(&mut self, target: ColorTarget, color: [u8; 4], cx: &mut Context<Self>) {
        let hex = to_hex(color);
        self.state.update(cx, |state, _| match target {
            ColorTarget::Foreground => state.fg_color = color,
            ColorTarget::Background => state.bg_color = color,
            ColorTarget::Text => {
                if state.selected_text_color.is_some() {
                    state.selected_text_color = Some(color);
                } else {
                    state.fg_color = color;
                }
            }
            ColorTarget::TextStroke => {
                if state.selected_layer_type.as_deref() == Some("text") {
                    state.selected_text_stroke_color = Some(color);
                } else {
                    state.text_stroke_color = color;
                }
            }
            ColorTarget::ShapeFill => {
                state.fg_color = color;
                if let Some(shape) = state.selected_shape.as_mut() {
                    shape.fill.color.clone_from(&hex);
                }
            }
            ColorTarget::ShapeStroke => {
                state.shape_stroke_color = color;
                if let Some(shape) = state.selected_shape.as_mut() {
                    shape.stroke.color.clone_from(&hex);
                }
            }
        });
        cx.notify();
    }

    /// A layer-backed colour target refuses when its layer is locked.
    fn color_target_locked(&self, target: ColorTarget, cx: &Context<Self>) -> bool {
        let edits_layer = {
            let state = self.state.read(cx);
            match target {
                ColorTarget::Text => state.selected_text_color.is_some(),
                ColorTarget::TextStroke => state.selected_layer_type.as_deref() == Some("text"),
                ColorTarget::ShapeFill | ColorTarget::ShapeStroke => state.selected_shape.is_some(),
                ColorTarget::Foreground | ColorTarget::Background => false,
            }
        };
        edits_layer && self.selected_layer(cx).is_ok_and(|(_, layer)| layer.locked)
    }

    pub(crate) fn color_picker_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.state.read(cx).color_picker.is_none() {
            return false;
        }
        match event.keystroke.key.as_str() {
            "escape" => {
                self.close_color_picker(false, window, cx);
                true
            }
            "enter" => {
                self.commit_color_picker(window, cx);
                true
            }
            _ => {
                let outcome = self.state.update(cx, |state, _| {
                    state
                        .color_picker
                        .as_mut()
                        .map_or(TextEditOutcome::Ignored, |session| {
                            session.hex.handle_key(event, InputFilter::Hex)
                        })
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
                                if let Some(session) = state.color_picker.as_mut() {
                                    session.hex.insert_filtered(&pasted, InputFilter::Hex);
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

    /// Enter / OK: adopt the typed hex when it parses, otherwise stay open so
    /// the user can fix or cancel instead of silently keeping a stale colour.
    pub(crate) fn commit_color_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.state.read(cx).color_picker.clone() else {
            return;
        };
        match parse_hex(&session.hex) {
            Some(color) => {
                self.release_color_picker_pointer(window);
                self.state.update(cx, |state, _| state.color_picker = None);
                // A released drag already wrote its colour; only a new value commits again.
                let force = session.last_committed != Some(color);
                self.apply_color(session.target, color, force, cx);
                window.focus(&self.canvas_focus_handle, cx);
                cx.notify();
            }
            None => self.set_status_error(Some("Color: enter #RRGGBB".to_string()), cx),
        }
    }

    pub(crate) fn swap_colors(&mut self, cx: &mut Context<Self>) {
        self.state.update(cx, |state, _| {
            std::mem::swap(&mut state.fg_color, &mut state.bg_color);
        });
        cx.notify();
    }

    /// The standard default pair: black foreground, white background.
    pub(crate) fn reset_colors(&mut self, cx: &mut Context<Self>) {
        self.state.update(cx, |state, _| {
            state.fg_color = [0, 0, 0, 255];
            state.bg_color = [255, 255, 255, 255];
        });
        cx.notify();
    }

    pub(crate) fn swap_colors_action(&mut self, _: &SwapColorsAction, cx: &mut Context<Self>) {
        self.swap_colors(cx);
    }

    pub(crate) fn reset_colors_action(&mut self, _: &ResetColorsAction, cx: &mut Context<Self>) {
        self.reset_colors(cx);
    }

    /// `force` writes core even when UI state already shows `color`.
    fn apply_color(
        &mut self,
        target: ColorTarget,
        color: [u8; 4],
        force: bool,
        cx: &mut Context<Self>,
    ) {
        if target == ColorTarget::Text {
            // Edit mode edits the layer; draw mode is the paint foreground.
            if self.state.read(cx).selected_text_color.is_some() {
                if !force && self.state.read(cx).selected_text_color == Some(color) {
                    return;
                }
                let result = self.edit_selected_text(cx, |data| data.color = to_hex(color));
                if let Err(error) = result {
                    self.set_status_error(Some(format!("Text: {error}")), cx);
                }
            } else {
                self.state.update(cx, |state, _| state.fg_color = color);
            }
            cx.notify();
            return;
        }
        if target == ColorTarget::TextStroke {
            if self.state.read(cx).selected_layer_type.as_deref() == Some("text") {
                if !force && self.state.read(cx).selected_text_stroke_color == Some(color) {
                    return;
                }
                self.set_text_stroke_color(color, cx);
            } else {
                self.state
                    .update(cx, |state, _| state.text_stroke_color = color);
                cx.notify();
            }
            return;
        }
        if target == ColorTarget::ShapeFill {
            // The shape fill always follows the paint foreground; edit mode
            // also writes the selected shape through core history, with the
            // same no-op guard as the stroke/text targets.
            let selected_fill = self
                .state
                .read(cx)
                .selected_shape
                .as_ref()
                .and_then(|shape| parse_hex(&shape.fill.color));
            self.state.update(cx, |state, _| state.fg_color = color);
            if let Some(current) = selected_fill {
                if !force && current == color {
                    cx.notify();
                    return;
                }
                self.set_shape_fill_color(color, cx);
            }
            cx.notify();
            return;
        }
        if target == ColorTarget::ShapeStroke && self.state.read(cx).selected_shape.is_some() {
            let current = self
                .state
                .read(cx)
                .selected_shape
                .as_ref()
                .and_then(|shape| parse_hex(&shape.stroke.color));
            if force || current != Some(color) {
                self.set_shape_stroke_color(color, cx);
            }
            return;
        }
        self.state.update(cx, |state, _| match target {
            ColorTarget::Foreground => state.fg_color = color,
            ColorTarget::Background => state.bg_color = color,
            // Choosing a stroke colour also enables the outline so a new
            // stroke colour is never invisible.
            ColorTarget::ShapeStroke => {
                state.shape_stroke_color = color;
                state.shape_stroke = true;
            }
            ColorTarget::Text => {}
            ColorTarget::TextStroke => {}
            ColorTarget::ShapeFill => {}
        });
        cx.notify();
    }
}
