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
use crate::state::{ColorPickerField, ColorPickerSession, ColorTarget, PickerArea};
use crate::text_edit::{InputFilter, TextEditBuffer, TextEditOutcome};

use super::App;

#[derive(Clone, PartialEq, Debug, Default, gpui_kit::Action)]
#[action(namespace = photrez, no_json)]
pub(crate) struct SwapColorsAction;

#[derive(Clone, PartialEq, Debug, Default, gpui_kit::Action)]
#[action(namespace = photrez, no_json)]
pub(crate) struct ResetColorsAction;

#[derive(Clone, PartialEq, Debug, Default, gpui_kit::Action)]
#[action(namespace = photrez, no_json)]
pub(crate) struct ColorPickerTabNext;

#[derive(Clone, PartialEq, Debug, Default, gpui_kit::Action)]
#[action(namespace = photrez, no_json)]
pub(crate) struct ColorPickerTabPrev;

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

    pub(crate) fn cancel_layer_backed_color_picker(&mut self, cx: &mut Context<Self>) {
        let is_layer_backed = self.state.read(cx).color_picker.as_ref().is_some_and(|s| {
            matches!(
                s.target,
                ColorTarget::Text
                    | ColorTarget::TextStroke
                    | ColorTarget::ShapeFill
                    | ColorTarget::ShapeStroke
            )
        });
        if !is_layer_backed {
            return;
        }
        let session = self.state.update(cx, |state, _| state.color_picker.take());
        if let Some(session) = session {
            self.revert_color(session, cx);
            cx.notify();
        }
    }

    pub(crate) fn open_color_picker(
        &mut self,
        target: ColorTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.release_color_picker_pointer(window);
        if let Some(existing) = self.state.update(cx, |state, _| state.color_picker.take()) {
            self.revert_color(existing, cx);
        }
        if self.color_target_locked(target, cx) {
            self.set_status_error(Some("Color: the selected layer is locked".into()), cx);
            return;
        }
        let original = self.current_color(target, cx);
        let hsv = rgb_to_hsv(original);
        self.state.update(cx, |state, _| {
            state.color_picker = Some(ColorPickerSession {
                target,
                hsv,
                original,
                hex: TextEditBuffer::new_selected(to_hex(original)),
                channels: ColorPickerSession::channel_buffers_for_hsv(hsv),
                active_field: Some(ColorPickerField::Hex),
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
        if self.color_picker_layer_preview.take().is_some() {
            self.discard_text_preview();
        }
        if !commit {
            self.revert_color(session, cx);
        }
        window.focus(&self.canvas_focus_handle, cx);
        cx.notify();
    }

    /// Put the opening colour back after Cancel.
    fn revert_color(&mut self, session: ColorPickerSession, cx: &mut Context<Self>) {
        if self.color_picker_layer_preview.take().is_some() {
            self.discard_text_preview();
        }
        if session.last_committed.is_some() {
            self.apply_color(session.target, session.original, true, cx);
        } else if session.preview.is_some() {
            self.restore_preview_ui_color(session.target, session.original, cx);
        }
    }

    fn restore_preview_ui_color(
        &mut self,
        target: ColorTarget,
        color: [u8; 4],
        cx: &mut Context<Self>,
    ) {
        let hex = to_hex(color);
        self.state.update(cx, |state, _| match target {
            ColorTarget::Foreground => state.fg_color = color,
            ColorTarget::Background => state.bg_color = color,
            ColorTarget::Text => {
                if let Some(session) = state.text_edit.as_mut() {
                    session.data.color.clone_from(&hex);
                }
                if state.selected_text_color.is_some() {
                    state.selected_text_color = Some(color);
                } else {
                    state.fg_color = color;
                }
            }
            ColorTarget::TextStroke => {
                if let Some(session) = state.text_edit.as_mut() {
                    session.data.stroke.color.clone_from(&hex);
                }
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
        if self.state.read(cx).text_edit.is_some() {
            self.refresh_text_preview(cx);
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
                sync_picker_channels(session, None);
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

    /// Sample a composited canvas pixel directly into the open Color Picker.
    pub(crate) fn sample_color_picker_pixel(&mut self, color: [u8; 4], cx: &mut Context<Self>) {
        let color = [color[0], color[1], color[2], 255];
        let target = self.state.update(cx, |state, _| {
            let session = state.color_picker.as_mut()?;
            session.hsv = rgb_to_hsv(color);
            session.hex.set_text_selected(to_hex(color));
            sync_picker_channels(session, None);
            session.preview = Some(color);
            Some(session.target)
        });
        if let Some(target) = target {
            self.preview_color(target, color, cx);
        }
    }

    pub(crate) fn focus_color_picker_field(
        &mut self,
        field: ColorPickerField,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.inline_text_mouse_up(cx);
        let preview_update = self.state.update(cx, |state, _| {
            let session = state.color_picker.as_mut()?;
            let mut updated_preview = None;
            if session.active_field != Some(field) {
                if session.active_field == Some(ColorPickerField::Hex) {
                    if let Some(color) = parse_hex(&session.hex) {
                        session.hex.set_text_selected(to_hex(color));
                        if color != hsv_to_rgb(session.hsv) {
                            session.hsv = rgb_to_hsv(color);
                            sync_picker_channels(session, None);
                            session.preview = Some(color);
                            updated_preview = Some((session.target, color));
                        }
                    } else {
                        session
                            .hex
                            .set_text_selected(to_hex(hsv_to_rgb(session.hsv)));
                    }
                } else if let Some(prev_idx) = session
                    .active_field
                    .and_then(ColorPickerField::channel_index)
                {
                    let values = ColorPickerSession::channel_values_for_hsv(session.hsv);
                    session.channels[prev_idx].set_text_selected(values[prev_idx].clone());
                }
                session.active_field = Some(field);
                match field.channel_index() {
                    Some(index) => session.channels[index].select_all(),
                    None => session.hex.select_all(),
                }
            }
            updated_preview
        });
        if let Some((target, color)) = preview_update {
            self.preview_color(target, color, cx);
        }
        window.focus(&self.picker_focus, cx);
        cx.notify();
    }

    pub(crate) fn blur_color_picker_field(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let has_active = self
            .state
            .read(cx)
            .color_picker
            .as_ref()
            .is_some_and(|session| session.active_field.is_some());
        if !has_active {
            return;
        }
        self.inline_text_mouse_up(cx);
        let preview_update = self.state.update(cx, |state, _| {
            let session = state.color_picker.as_mut()?;
            let active = session.active_field.take()?;
            let mut updated_preview = None;
            match active.channel_index() {
                None => {
                    if let Some(color) = parse_hex(&session.hex) {
                        session.hex.set_text_selected(to_hex(color));
                        if color != hsv_to_rgb(session.hsv) {
                            session.hsv = rgb_to_hsv(color);
                            sync_picker_channels(session, None);
                            session.preview = Some(color);
                            updated_preview = Some((session.target, color));
                        }
                    } else {
                        session
                            .hex
                            .set_text_selected(to_hex(hsv_to_rgb(session.hsv)));
                    }
                }
                Some(index) => {
                    let values = ColorPickerSession::channel_values_for_hsv(session.hsv);
                    if let Ok(parsed) = session.channels[index].as_str().trim().parse::<u32>() {
                        let clamped = parsed.min(active.max_value());
                        let formatted = clamped.to_string();
                        session.channels[index].set_text_selected(formatted.clone());
                        if formatted != values[index] {
                            let color = apply_channel_value(session, index, clamped);
                            updated_preview = Some((session.target, color));
                        }
                    } else {
                        session.channels[index].set_text_selected(values[index].clone());
                    }
                }
            }
            updated_preview
        });
        if let Some((target, color)) = preview_update {
            self.preview_color(target, color, cx);
        }
        window.focus(&self.picker_focus, cx);
        cx.notify();
    }

    /// End a picker drag without writing core history; OK commits once.
    pub(crate) fn finish_color_picker_drag(&mut self, cx: &mut Context<Self>) {
        cx.notify();
    }

    /// Paint the drag colour into derived UI state and live canvas preview: no core history.
    fn preview_color(&mut self, target: ColorTarget, color: [u8; 4], cx: &mut Context<Self>) {
        let hex = to_hex(color);
        self.state.update(cx, |state, _| match target {
            ColorTarget::Foreground => state.fg_color = color,
            ColorTarget::Background => state.bg_color = color,
            ColorTarget::Text => {
                if let Some(session) = state.text_edit.as_mut() {
                    session.data.color.clone_from(&hex);
                }
                if state.selected_text_color.is_some() {
                    state.selected_text_color = Some(color);
                } else {
                    state.fg_color = color;
                }
            }
            ColorTarget::TextStroke => {
                if let Some(session) = state.text_edit.as_mut() {
                    session.data.stroke.color.clone_from(&hex);
                }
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
        match target {
            ColorTarget::Text | ColorTarget::TextStroke => {
                if self.state.read(cx).text_edit.is_some() {
                    self.refresh_text_preview(cx);
                } else if let Ok((_, layer)) = self.selected_layer_for_cursor(cx)
                    && !layer.locked
                    && let Some(committed) = layer.text_data.clone()
                {
                    let mut draft = committed.clone();
                    if target == ColorTarget::Text {
                        draft.color = hex;
                    } else {
                        draft.stroke.color = hex;
                    }
                    self.color_picker_layer_preview = Some(super::ColorPickerLayerPreview::Text {
                        layer_id: layer.id.clone(),
                        committed: committed.clone(),
                        draft: draft.clone(),
                    });
                    if self.gpu_viewport.healthy() {
                        self.discard_text_preview();
                    } else {
                        self.refresh_layer_draft_cpu(&layer.id, &committed, &draft, cx);
                    }
                }
            }
            ColorTarget::ShapeFill | ColorTarget::ShapeStroke => {
                if let Ok((_, layer)) = self.selected_layer_for_cursor(cx)
                    && !layer.locked
                    && let Some(committed) = layer.shape_params.clone()
                {
                    let mut draft = committed.clone();
                    if target == ColorTarget::ShapeFill {
                        draft.fill.color = hex;
                    } else {
                        draft.stroke.color = hex;
                    }
                    self.color_picker_layer_preview = Some(super::ColorPickerLayerPreview::Shape {
                        layer_id: layer.id.clone(),
                        draft: draft.clone(),
                    });
                    if self.gpu_viewport.healthy() {
                        self.discard_text_preview();
                    } else {
                        self.refresh_shape_draft_cpu(&layer.id, &draft, cx);
                    }
                }
            }
            ColorTarget::Foreground | ColorTarget::Background => {}
        }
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

    pub(crate) fn step_color_picker_tab(
        &mut self,
        backward: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(active_field) = self
            .state
            .read(cx)
            .color_picker
            .as_ref()
            .map(|session| session.active_field)
        else {
            return;
        };
        let next = match active_field {
            Some(field) => field.step_tab(backward),
            None if backward => ColorPickerField::Hex,
            None => ColorPickerField::H,
        };
        self.focus_color_picker_field(next, window, cx);
    }

    pub(crate) fn color_picker_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(active_field) = self
            .state
            .read(cx)
            .color_picker
            .as_ref()
            .map(|session| session.active_field)
        else {
            return false;
        };
        let key = event.keystroke.key.as_str();
        let mods = &event.keystroke.modifiers;
        match key {
            "escape" => {
                self.close_color_picker(false, window, cx);
                cx.stop_propagation();
                true
            }
            "enter" => {
                self.commit_color_picker(window, cx);
                cx.stop_propagation();
                true
            }
            "tab" if !mods.control && !mods.alt && !mods.platform => {
                let next = match active_field {
                    Some(field) => field.step_tab(mods.shift),
                    None if mods.shift => ColorPickerField::Hex,
                    None => ColorPickerField::H,
                };
                self.focus_color_picker_field(next, window, cx);
                cx.stop_propagation();
                true
            }
            "up" | "down"
                if !mods.control
                    && !mods.alt
                    && !mods.platform
                    && active_field
                        .and_then(ColorPickerField::channel_index)
                        .is_some() =>
            {
                if let Some(index) = active_field.and_then(ColorPickerField::channel_index) {
                    self.step_color_picker_channel(index, key == "up", mods.shift, cx);
                    cx.stop_propagation();
                    return true;
                }
                false
            }
            _ => {
                let Some(active_field) = active_field else {
                    return false;
                };
                let filter = if active_field == ColorPickerField::Hex {
                    InputFilter::Hex
                } else {
                    InputFilter::Numeric {
                        allow_decimal: false,
                        allow_negative: false,
                        max_len: Some(3),
                    }
                };
                let outcome = self.state.update(cx, |state, _| {
                    state
                        .color_picker
                        .as_mut()
                        .map_or(TextEditOutcome::Ignored, |session| {
                            match active_field.channel_index() {
                                Some(index) => session.channels[index].handle_key(event, filter),
                                None => session.hex.handle_key(event, filter),
                            }
                        })
                });
                match outcome {
                    TextEditOutcome::Ignored => false,
                    TextEditOutcome::Moved => {
                        cx.notify();
                        true
                    }
                    TextEditOutcome::Changed => {
                        if let Some(index) = active_field.channel_index() {
                            self.apply_color_picker_channel(index, cx);
                        } else {
                            cx.notify();
                        }
                        true
                    }
                    TextEditOutcome::Copy(text) => {
                        cx.write_to_clipboard(ClipboardItem::new_string(text));
                        true
                    }
                    TextEditOutcome::Cut(text) => {
                        cx.write_to_clipboard(ClipboardItem::new_string(text));
                        if let Some(index) = active_field.channel_index() {
                            self.apply_color_picker_channel(index, cx);
                        } else {
                            cx.notify();
                        }
                        true
                    }
                    TextEditOutcome::Paste => {
                        if let Some(pasted) = cx.read_from_clipboard().and_then(|item| item.text())
                        {
                            let changed = self.state.update(cx, |state, _| {
                                state.color_picker.as_mut().is_some_and(
                                    |session| match active_field.channel_index() {
                                        Some(index) => {
                                            session.channels[index].insert_filtered(&pasted, filter)
                                        }
                                        None => session.hex.insert_filtered(&pasted, filter),
                                    },
                                )
                            });
                            if changed && let Some(index) = active_field.channel_index() {
                                self.apply_color_picker_channel(index, cx);
                            } else {
                                cx.notify();
                            }
                        }
                        true
                    }
                }
            }
        }
    }

    fn step_color_picker_channel(
        &mut self,
        index: usize,
        increment: bool,
        shift: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(field) = ColorPickerField::from_channel_index(index) else {
            return;
        };
        let max_val = field.max_value() as i32;
        let step = if shift { 10 } else { 1 };
        let delta = if increment { step } else { -step };
        let preview_update = self.state.update(cx, |state, _| {
            let session = state.color_picker.as_mut()?;
            let current = session.channels[index]
                .as_str()
                .trim()
                .parse::<i32>()
                .ok()
                .unwrap_or_else(|| {
                    let values = ColorPickerSession::channel_values_for_hsv(session.hsv);
                    values[index].parse::<i32>().unwrap_or(0)
                });
            let next = (current + delta).clamp(0, max_val) as u32;
            session.channels[index].set_text_selected(next.to_string());
            let color = apply_channel_value(session, index, next);
            Some((session.target, color))
        });
        if let Some((target, color)) = preview_update {
            self.preview_color(target, color, cx);
        }
    }

    fn apply_color_picker_channel(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(field) = ColorPickerField::from_channel_index(index) else {
            return;
        };
        let max_val = field.max_value();
        let preview_update = self.state.update(cx, |state, _| {
            let session = state.color_picker.as_mut()?;
            let Ok(parsed) = session.channels[index].as_str().trim().parse::<u32>() else {
                return None;
            };
            let clamped = parsed.min(max_val);
            if clamped != parsed {
                session.channels[index].set_text_end(clamped.to_string());
            }
            let color = apply_channel_value(session, index, clamped);
            Some((session.target, color))
        });
        if let Some((target, color)) = preview_update {
            self.preview_color(target, color, cx);
        } else {
            cx.notify();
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
                if self.color_picker_layer_preview.take().is_some() {
                    self.discard_text_preview();
                }
                let force = session.last_committed != Some(color) && color != session.original;
                self.apply_color(session.target, color, force, cx);
                window.focus(&self.canvas_focus_handle, cx);
                cx.notify();
            }
            None => self.set_status_error(Some("Color: enter #RRGGBB".to_string()), cx),
        }
    }

    pub(crate) fn swap_colors(&mut self, cx: &mut Context<Self>) {
        self.cancel_palette_color_picker(cx);
        self.state.update(cx, |state, _| {
            std::mem::swap(&mut state.fg_color, &mut state.bg_color);
        });
        cx.notify();
    }

    /// The standard default pair: black foreground, white background.
    pub(crate) fn reset_colors(&mut self, cx: &mut Context<Self>) {
        self.cancel_palette_color_picker(cx);
        self.state.update(cx, |state, _| {
            state.fg_color = [0, 0, 0, 255];
            state.bg_color = [255, 255, 255, 255];
        });
        cx.notify();
    }

    fn cancel_palette_color_picker(&mut self, cx: &mut Context<Self>) {
        let is_palette =
            self.state.read(cx).color_picker.as_ref().is_some_and(|s| {
                matches!(s.target, ColorTarget::Foreground | ColorTarget::Background)
            });
        if !is_palette {
            return;
        }
        let session = self.state.update(cx, |state, _| state.color_picker.take());
        if let Some(session) = session {
            self.revert_color(session, cx);
        }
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

fn sync_picker_channels(session: &mut ColorPickerSession, skip_index: Option<usize>) {
    let values = ColorPickerSession::channel_values_for_hsv(session.hsv);
    for (index, value) in values.into_iter().enumerate() {
        if skip_index == Some(index) {
            continue;
        }
        session.channels[index].set_text_selected(value);
    }
}

fn apply_channel_value(session: &mut ColorPickerSession, index: usize, value: u32) -> [u8; 4] {
    match index {
        0 => session.hsv.h = (value as f32).clamp(0.0, 360.0),
        1 => session.hsv.s = (value as f32 / 100.0).clamp(0.0, 1.0),
        2 => session.hsv.v = (value as f32 / 100.0).clamp(0.0, 1.0),
        3..=5 => {
            let mut rgb = hsv_to_rgb(session.hsv);
            rgb[index - 3] = value.min(255) as u8;
            session.hsv = rgb_to_hsv(rgb);
            session.hex.set_text_selected(to_hex(rgb));
            sync_picker_channels(session, Some(index));
            session.preview = Some(rgb);
            return rgb;
        }
        _ => {}
    }
    let rgb = hsv_to_rgb(session.hsv);
    session.hex.set_text_selected(to_hex(rgb));
    sync_picker_channels(session, Some(index));
    session.preview = Some(rgb);
    rgb
}
