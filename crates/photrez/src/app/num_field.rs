//! Inline numeric edits: a focused field commits valid keystrokes live,
//! Escape restores the value the edit started from, and Enter ends the edit.

use gpui_kit::{ClipboardItem, Context, KeyDownEvent, MouseDownEvent, MouseMoveEvent, Window};

use crate::state::NumFieldSession;
use crate::text_edit::{ActiveTextTarget, InputFilter, TextEditBuffer, TextEditOutcome};

use super::App;

/// Every inline numeric field the app opens. A row whose id is absent here gets no focus
/// handle, so Tab cannot reach it; adding a field means adding its id here as well.
/// Traversal order comes from the view tree, not from this list.
pub(crate) const NUM_FIELD_IDS: [&str; 33] = [
    "opt-text-size",
    "opt-text-stroke-width",
    "opt-tolerance",
    "opt-shape-radius",
    "opt-stroke-width",
    "opt-crop-angle",
    "opt-brush-size",
    "opt-brush-hardness",
    "opt-brush-opacity",
    "opt-brush-flow",
    "opt-brush-smoothing",
    "sel-x",
    "sel-y",
    "sel-w",
    "sel-h",
    "sel-r",
    "num-x",
    "num-y",
    "num-r",
    "prop-x",
    "prop-y",
    "prop-r",
    "prop-w",
    "prop-h",
    "prop-text-size",
    "prop-text-line-height",
    "prop-text-letter-spacing",
    "print-margins",
    "print-width",
    "print-height",
    "print-copies",
    "print-scale",
    "layers-opacity",
];

const PRINT_PPI: f64 = 300.0;

pub(crate) fn print_unit_to_mm(value: f64, unit: &str) -> f64 {
    match unit {
        "cm" => value * 10.0,
        "in" => value * 25.4,
        "px" => value * 25.4 / PRINT_PPI,
        _ => value,
    }
}

pub(crate) fn begin_crop_angle_field(
    app: &mut App,
    id: &'static str,
    window: &mut Window,
    cx: &mut Context<App>,
) {
    let rotation = app.state.read(cx).crop.rotation;
    app.begin_num_field(id, rotation, window, cx);
}

impl App {
    pub(crate) fn begin_num_field(
        &mut self,
        id: &'static str,
        value: f64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.state.read(cx).crop.edit.is_some() {
            self.crop_commit_edit(cx);
        }
        self.inline_text_mouse_up(cx);
        let original = format!("{value}");
        let print_unit = self.state.read(cx).print.unit.clone();
        let seed = format_num_field_seed(id, value, &print_unit);
        if id != "print-margins" {
            self.print_margins_before_edit = None;
        }
        if id == "print-scale" {
            let print = &self.state.read(cx).print;
            self.print_scale_before_edit = Some((print.scale_to_fit, print.scale_percent));
        } else {
            self.print_scale_before_edit = None;
        }
        self.state.update(cx, |state, _| {
            state.num_field = Some(NumFieldSession {
                id,
                edit: TextEditBuffer::new_selected(seed),
                original,
                dirty: false,
                applied_live: false,
            });
        });
        if let Some(handle) = self.state.read(cx).num_field_focus_for(id) {
            window.focus(&handle, cx);
        }
        cx.notify();
    }

    /// Whether the open edit belongs to this row. A keystroke that arrives on a
    /// focused row edits that row's session and no other.
    pub(crate) fn num_field_row_is_editing(&self, id: &'static str, cx: &gpui_kit::App) -> bool {
        self.state
            .read(cx)
            .num_field
            .as_ref()
            .is_some_and(|field| field.id == id)
    }

    pub(crate) fn blur_active_inline_text_outside(
        &mut self,
        position: gpui_kit::Point<gpui_kit::Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(id) = self.state.read(cx).num_field.as_ref().map(|field| field.id) {
            let inside = cx
                .default_global::<crate::text_edit::ActiveTextLayoutGlobal>()
                .0
                .borrow()
                .contains_target(ActiveTextTarget::NumField(id), position);
            if !inside {
                self.commit_num_field(cx);
                self.release_field_focus(window, cx);
            }
        }
        if self.state.read(cx).crop.edit.is_some() {
            let inside = cx
                .default_global::<crate::text_edit::ActiveTextLayoutGlobal>()
                .0
                .borrow()
                .contains_target(ActiveTextTarget::CropEdit, position);
            if !inside {
                self.crop_commit_edit(cx);
                self.release_field_focus(window, cx);
            }
        }
        if let Some(field) = self
            .state
            .read(cx)
            .new_document
            .as_ref()
            .and_then(|session| session.field)
        {
            let inside = cx
                .default_global::<crate::text_edit::ActiveTextLayoutGlobal>()
                .0
                .borrow()
                .contains_target(ActiveTextTarget::NewDocument(field), position);
            if !inside {
                self.blur_new_document_field(window, cx);
            }
        }
        if let Some(field) = self
            .state
            .read(cx)
            .resize_canvas
            .as_ref()
            .and_then(|session| session.field)
        {
            let inside = cx
                .default_global::<crate::text_edit::ActiveTextLayoutGlobal>()
                .0
                .borrow()
                .contains_target(ActiveTextTarget::Resize(field), position);
            if !inside {
                self.blur_resize_field(window, cx);
            }
        }
        if let Some(field) = self
            .state
            .read(cx)
            .color_picker
            .as_ref()
            .and_then(|session| session.active_field)
        {
            let target = match field.channel_index() {
                Some(index) => ActiveTextTarget::ColorPickerChannel(index),
                None => ActiveTextTarget::ColorPickerHex,
            };
            let inside = cx
                .default_global::<crate::text_edit::ActiveTextLayoutGlobal>()
                .0
                .borrow()
                .contains_target(target, position);
            if !inside {
                self.blur_color_picker_field(window, cx);
            }
        }
    }

    pub(crate) fn release_field_focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        if let Some(dialog) = state.active_dialog {
            let target = match dialog {
                crate::state::DialogId::ResizeCanvas => &self.resize_focus,
                crate::state::DialogId::NewDocument => &self.new_document_focus,
                _ => &self.dialog_focus,
            };
            window.focus(target, cx);
            return;
        }
        if state.color_picker.is_none() && state.rename_layer.is_none() {
            window.focus(&self.canvas_focus_handle, cx);
        }
    }

    /// Ends the open edit keeping what the user typed, the path Enter takes.
    /// An empty buffer restores the value the edit started from.
    pub(crate) fn commit_num_field(&mut self, cx: &mut Context<Self>) {
        let Some((id, buffer, original, dirty, applied_live)) =
            self.state.read(cx).num_field.as_ref().map(|field| {
                (
                    field.id,
                    field.edit.as_str().to_string(),
                    field.original.clone(),
                    field.dirty,
                    field.applied_live,
                )
            })
        else {
            return;
        };
        if buffer.trim().is_empty() {
            self.cancel_num_field(cx);
            return;
        }
        self.state.update(cx, |state, _| state.num_field = None);
        self.shape_radius_before_edit = None;
        self.print_margins_before_edit = None;
        self.print_scale_before_edit = None;
        if dirty && id == "opt-crop-angle" {
            if applied_live && let Ok(opening) = original.trim().parse::<f64>() {
                self.state
                    .update(cx, |state, _| state.crop.rotation = opening);
            }
            self.apply_num_field_value(id, &buffer, cx);
        } else if dirty && !applied_live {
            self.apply_num_field_value(id, &buffer, cx);
        } else {
            cx.notify();
        }
    }

    /// Feeds a keystroke to one focused numeric row. Tab moves focus before the
    /// keystroke is delivered, so the row the user left commits its typed value
    /// and this row opens through `open`, the same path its click takes. That
    /// makes Tab-then-type behave like click-then-type, seed replacement
    /// included. Escape, Enter and Backspace stay with the open session, so
    /// their behaviour does not move.
    pub(crate) fn num_field_key_in_row<F>(
        &mut self,
        id: &'static str,
        event: &KeyDownEvent,
        window: &mut Window,
        open: F,
        cx: &mut Context<Self>,
    ) where
        F: FnOnce(&mut Self, &mut Window, &mut Context<Self>),
    {
        let is_mac = cfg!(target_os = "macos");
        let is_activate = !crate::input_policy::shortcut_chord(&event.keystroke.modifiers, is_mac)
            && matches!(event.keystroke.key.as_str(), "enter" | "space");
        if !self.num_field_row_is_editing(id, cx) && is_activate {
            self.commit_num_field(cx);
            open(self, window, cx);
            cx.stop_propagation();
            return;
        }
        let is_step = !event.keystroke.modifiers.control
            && !event.keystroke.modifiers.alt
            && !event.keystroke.modifiers.platform
            && matches!(event.keystroke.key.as_str(), "up" | "down");
        let is_paste = crate::input_policy::secondary(&event.keystroke.modifiers, is_mac)
            && !event.keystroke.modifiers.alt
            && !event.keystroke.modifiers.shift
            && event.keystroke.key == "v";
        if !self.num_field_row_is_editing(id, cx)
            && (numeric_key(event).is_some() || is_paste || is_step)
        {
            self.commit_num_field(cx);
            open(self, window, cx);
        }
        let was_editing = self.num_field_row_is_editing(id, cx);
        self.num_field_key(event, cx);
        if was_editing && self.state.read(cx).num_field.is_none() {
            self.release_field_focus(window, cx);
        }
    }

    pub(crate) fn begin_text_size_field(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let size = {
            let state = self.state.read(cx);
            if state.selected_layer_type.as_deref() == Some("text") {
                state.selected_text_font_size
            } else {
                state.text_font_size
            }
        };
        self.begin_num_field("opt-text-size", size, window, cx);
    }

    /// The inspector's typography fields share this opener; `id` selects the value.
    pub(crate) fn begin_text_property_field(
        &mut self,
        id: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let value = {
            let state = self.state.read(cx);
            match id {
                "prop-text-line-height" => state.selected_text_line_height,
                "prop-text-letter-spacing" => state.selected_text_letter_spacing,
                _ => state.selected_text_font_size,
            }
        };
        self.begin_num_field(id, value, window, cx);
    }

    pub(crate) fn begin_fill_tolerance_field(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let tolerance = self.state.read(cx).fill_tolerance as f64;
        self.begin_num_field("opt-tolerance", tolerance, window, cx);
    }

    pub(crate) fn begin_shape_radius_field(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let radius = {
            let state = self.state.read(cx);
            state
                .selected_shape
                .as_ref()
                .map_or(state.shape_radius, |params| params.radius)
        };
        self.shape_radius_before_edit = Some(self.state.read(cx).shape_radius);
        self.begin_num_field("opt-shape-radius", radius, window, cx);
    }

    pub(crate) fn begin_stroke_width_field(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let width = {
            let state = self.state.read(cx);
            state
                .selected_shape
                .as_ref()
                .map_or(state.shape_stroke_width, |params| params.stroke.width)
        };
        self.begin_num_field("opt-stroke-width", width, window, cx);
    }

    /// Opens one of the selection bar's five fields.
    /// The fields only exist while a pixel
    /// selection is committed, so the seed value reads the committed state.
    pub(crate) fn begin_selection_field(
        &mut self,
        id: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(selection) = self.committed_selection() else {
            return;
        };
        let value = match id {
            "sel-x" => selection.x,
            "sel-y" => selection.y,
            "sel-w" => selection.width,
            "sel-h" => selection.height,
            "sel-r" => selection.angle,
            _ => return,
        };
        self.begin_num_field(id, value, window, cx);
    }

    /// Opens one of the editable transform fields: the Move bar's (`num-*`) or
    /// the Properties panel's (`prop-*`). A row whose lock flag is set keeps
    /// its disabled state, so its click does nothing.
    pub(crate) fn begin_transform_field(
        &mut self,
        id: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(readout) = self.transform_readout(cx) else {
            return;
        };
        let value = match id {
            "num-x" | "prop-x" => readout.x,
            "num-y" | "prop-y" => readout.y,
            "num-r" | "prop-r" => readout.rotation,
            "prop-w" => readout.width,
            "prop-h" => readout.height,
            _ => return,
        };
        if !readout.editable(id.chars().next_back().unwrap_or(' ')) {
            return;
        }
        self.begin_num_field(id, value, window, cx);
    }

    pub(crate) fn begin_text_stroke_width_field(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let width = self.effective_text_stroke_width(cx);
        let width = if width > 0.0 { width } else { 4.0 };
        self.begin_num_field("opt-text-stroke-width", width, window, cx);
    }

    /// Opens one of the brush bar's five numeric fields. Percent fields seed
    /// the buffer with 0..100, matching what the field shows.
    pub(crate) fn begin_brush_field(
        &mut self,
        id: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let eraser = self.state.read(cx).active_tool == crate::state::ToolId::Eraser;
        let state = self.state.read(cx);
        let settings = if eraser { state.eraser } else { state.brush };
        let value = match id {
            "opt-brush-size" => settings.size,
            "opt-brush-hardness" => settings.hardness * 100.0,
            "opt-brush-opacity" => settings.opacity * 100.0,
            "opt-brush-flow" => settings.flow * 100.0,
            "opt-brush-smoothing" => settings.smoothing,
            _ => return,
        };
        self.begin_num_field(id, value, window, cx);
    }

    /// Opens the Print dialog's Width or Height row. The view supplies the pair
    /// of sizes the row shows at 100 % scale in its own unit, so the commit
    /// divides by that basis and never converts units a second time.
    pub(crate) fn begin_print_size_field(
        &mut self,
        id: &'static str,
        basis: (f64, f64),
        value: f64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.state.update(cx, |state, _| {
            state.print.size_basis = Some(basis);
        });
        self.begin_num_field(id, value, window, cx);
    }

    /// Writes a typed printed size back as the scale percentage the dialog
    /// already drives. A size is a scale question here, not a second paper
    /// authority, so the row keeps one owner.
    fn set_print_size(&mut self, width_axis: bool, value: f64, cx: &mut Context<Self>) {
        let basis = match (width_axis, self.state.read(cx).print.size_basis) {
            (_, None) => return,
            (true, Some((basis, _))) => basis,
            (false, Some((_, basis))) => basis,
        };
        if basis <= 0.0 || !basis.is_finite() {
            return;
        }
        let percent = (value / basis * 100.0).round().clamp(1.0, 1000.0) as u32;
        self.state.update(cx, |state, _| {
            state.print.scale_to_fit = false;
            state.print.scale_percent = percent;
        });
    }

    pub(crate) fn begin_print_margins_field(
        &mut self,
        value: f64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.num_field_row_is_editing("print-margins", cx) {
            if let Some(handle) = self.state.read(cx).num_field_focus_for("print-margins") {
                window.focus(&handle, cx);
            }
            return;
        }
        self.print_margins_before_edit = Some(self.state.read(cx).print.margins_mm);
        self.begin_num_field("print-margins", value, window, cx);
    }

    fn set_print_margins(&mut self, value: f64, cx: &mut Context<Self>) {
        if !value.is_finite() || value < 0.0 {
            return;
        }
        self.state.update(cx, |state, _| {
            let paper = crate::app::selected_print_paper(&state.print);
            let (page_w, page_h) = crate::app::oriented_paper_mm(&paper, state.print.landscape);
            let max_mm = crate::app::max_print_margin_mm(page_w, page_h);
            let mm = print_unit_to_mm(value, &state.print.unit);
            state.print.margins_mm = mm.clamp(0.0, max_mm);
        });
    }

    pub(crate) fn cancel_num_field(&mut self, cx: &mut Context<Self>) {
        let Some((id, original, applied_live)) = self
            .state
            .read(cx)
            .num_field
            .as_ref()
            .map(|field| (field.id, field.original.clone(), field.applied_live))
        else {
            return;
        };
        self.state.update(cx, |state, _| state.num_field = None);
        if id == "opt-shape-radius" {
            if applied_live {
                self.apply_num_field_value(id, &original, cx);
            }
            if let Some(next_default) = self.shape_radius_before_edit.take() {
                self.state
                    .update(cx, |state, _| state.shape_radius = next_default);
            }
        } else if id == "print-margins" {
            if let Some(previous_mm) = self.print_margins_before_edit.take() {
                self.state.update(cx, |state, _| {
                    let paper = crate::app::selected_print_paper(&state.print);
                    let (page_w, page_h) =
                        crate::app::oriented_paper_mm(&paper, state.print.landscape);
                    let max_mm = crate::app::max_print_margin_mm(page_w, page_h);
                    state.print.margins_mm = previous_mm.clamp(0.0, max_mm);
                });
            } else if applied_live {
                self.apply_num_field_value(id, &original, cx);
            }
        } else if id == "print-scale" {
            if let Some((scale_to_fit, scale_percent)) = self.print_scale_before_edit.take() {
                self.state.update(cx, |state, _| {
                    state.print.scale_to_fit = scale_to_fit;
                    state.print.scale_percent = scale_percent;
                });
            } else if applied_live {
                self.apply_num_field_value(id, &original, cx);
            }
        } else if id == "opt-crop-angle" {
            if applied_live && let Ok(opening) = original.trim().parse::<f64>() {
                self.state
                    .update(cx, |state, _| state.crop.rotation = opening);
            }
        } else if applied_live {
            self.apply_num_field_value(id, &original, cx);
        }
        cx.notify();
    }

    pub(crate) fn num_field_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        let editing = self.state.read(cx).num_field.is_some();
        let filter = InputFilter::Numeric {
            allow_decimal: true,
            allow_negative: true,
            max_len: None,
        };
        let handled = match event.keystroke.key.as_str() {
            "escape" => {
                // Only an active edit owns Escape; idle rows leave it to the dialog.
                if !editing {
                    return false;
                }
                self.cancel_num_field(cx);
                true
            }
            "enter" if editing => {
                self.commit_num_field(cx);
                true
            }
            "enter" => false,
            "up" | "down"
                if editing
                    && !event.keystroke.modifiers.control
                    && !event.keystroke.modifiers.alt
                    && !event.keystroke.modifiers.platform =>
            {
                self.step_num_field(
                    event.keystroke.key.as_str() == "up",
                    event.keystroke.modifiers.shift,
                    cx,
                );
                true
            }
            _ if !editing => false,
            _ => {
                let outcome = self.state.update(cx, |state, _| {
                    state
                        .num_field
                        .as_mut()
                        .map_or(TextEditOutcome::Ignored, |field| {
                            let outcome = field.edit.handle_key(event, filter);
                            if matches!(outcome, TextEditOutcome::Changed | TextEditOutcome::Cut(_))
                            {
                                field.dirty = true;
                            }
                            outcome
                        })
                });
                match outcome {
                    TextEditOutcome::Ignored => false,
                    TextEditOutcome::Moved => {
                        cx.notify();
                        true
                    }
                    TextEditOutcome::Changed => {
                        self.apply_num_field_buffer(cx);
                        true
                    }
                    TextEditOutcome::Copy(text) => {
                        cx.write_to_clipboard(ClipboardItem::new_string(text));
                        true
                    }
                    TextEditOutcome::Cut(text) => {
                        cx.write_to_clipboard(ClipboardItem::new_string(text));
                        self.apply_num_field_buffer(cx);
                        true
                    }
                    TextEditOutcome::Paste => {
                        if let Some(pasted) = cx.read_from_clipboard().and_then(|item| item.text())
                        {
                            let changed = self.state.update(cx, |state, _| {
                                state.num_field.as_mut().is_some_and(|field| {
                                    let inserted = field.edit.insert_filtered(&pasted, filter);
                                    if inserted {
                                        field.dirty = true;
                                    }
                                    inserted
                                })
                            });
                            if changed {
                                self.apply_num_field_buffer(cx);
                            } else {
                                cx.notify();
                            }
                        }
                        true
                    }
                }
            }
        };
        if handled {
            // The field owns the key; a dialog's Escape handler must not also run.
            cx.stop_propagation();
        }
        handled
    }

    pub(crate) fn inline_text_mouse_down(
        &mut self,
        target: ActiveTextTarget,
        event: &MouseDownEvent,
        cx: &mut Context<Self>,
    ) {
        let layout_cell = cx
            .default_global::<crate::text_edit::ActiveTextLayoutGlobal>()
            .0
            .clone();
        let (is_double, index) = {
            let mut layout = layout_cell.borrow_mut();
            if layout.target != Some(target) {
                layout.dragging = None;
                return;
            }
            let is_double = layout.record_click(target, event.position, event.click_count);
            let index = layout.index_for_x(event.position.x);
            layout.dragging = if is_double { None } else { Some(target) };
            (is_double, index)
        };
        self.update_active_text_buffer(target, cx, |buffer| {
            if is_double {
                buffer.select_all();
            } else {
                buffer.click_at(index, event.modifiers.shift);
            }
        });
        cx.notify();
    }

    pub(crate) fn inline_text_mouse_move(
        &mut self,
        target: ActiveTextTarget,
        event: &MouseMoveEvent,
        cx: &mut Context<Self>,
    ) {
        if event.pressed_button != Some(gpui_kit::MouseButton::Left) {
            return;
        }
        let layout_cell = cx
            .default_global::<crate::text_edit::ActiveTextLayoutGlobal>()
            .0
            .clone();
        let index = {
            let layout = layout_cell.borrow();
            if layout.dragging != Some(target) {
                return;
            }
            layout.index_for_x(event.position.x)
        };
        self.update_active_text_buffer(target, cx, |buffer| {
            buffer.drag_to(index);
        });
        cx.notify();
    }

    pub(crate) fn inline_text_mouse_up(&mut self, cx: &mut Context<Self>) {
        let layout_cell = cx
            .default_global::<crate::text_edit::ActiveTextLayoutGlobal>()
            .0
            .clone();
        layout_cell.borrow_mut().dragging = None;
    }

    fn update_active_text_buffer(
        &mut self,
        target: ActiveTextTarget,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut TextEditBuffer),
    ) {
        self.state.update(cx, |state, _| match target {
            ActiveTextTarget::NumField(id) => {
                if let Some(session) = state.num_field.as_mut().filter(|s| s.id == id) {
                    f(&mut session.edit);
                }
            }
            ActiveTextTarget::Rename => {
                if let Some(session) = state.rename_layer.as_mut() {
                    f(&mut session.edit);
                }
            }
            ActiveTextTarget::NewDocument(field) => {
                if let Some(session) = state.new_document.as_mut() {
                    match field {
                        crate::state::NewDocField::Name => f(&mut session.name),
                        crate::state::NewDocField::Width => f(&mut session.width_text),
                        crate::state::NewDocField::Height => f(&mut session.height_text),
                    }
                }
            }
            ActiveTextTarget::Resize(field) => {
                if let Some(session) = state.resize_canvas.as_mut() {
                    if field == 0 {
                        f(&mut session.width);
                    } else {
                        f(&mut session.height);
                    }
                }
            }
            ActiveTextTarget::ColorPickerHex => {
                if let Some(session) = state.color_picker.as_mut() {
                    f(&mut session.hex);
                }
            }
            ActiveTextTarget::CropEdit => {
                if let Some(edit) = state.crop.edit.as_mut() {
                    f(edit);
                }
            }
            ActiveTextTarget::FontPickerSearch => {
                f(&mut state.font_search);
            }
            ActiveTextTarget::ColorPickerChannel(index) => {
                if let Some(session) = state.color_picker.as_mut()
                    && let Some(buffer) = session.channels.get_mut(index)
                {
                    f(buffer);
                }
            }
        });
    }

    fn step_num_field(&mut self, increment: bool, shift: bool, cx: &mut Context<Self>) {
        let Some((id, current, print_unit)) = ({
            let state = self.state.read(cx);
            state.num_field.as_ref().map(|field| {
                let parsed = field
                    .edit
                    .as_str()
                    .trim()
                    .parse::<f64>()
                    .ok()
                    .filter(|value| value.is_finite())
                    .or_else(|| {
                        field
                            .original
                            .trim()
                            .parse::<f64>()
                            .ok()
                            .filter(|value| value.is_finite())
                    })
                    .unwrap_or(0.0);
                (field.id, parsed, state.print.unit.clone())
            })
        }) else {
            return;
        };
        let fine = matches!(id, "prop-text-line-height" | "opt-crop-angle");
        let base = if fine { 0.1 } else { 1.0 };
        let magnitude = if shift { base * 10.0 } else { base };
        let delta = if increment { magnitude } else { -magnitude };
        let mut next = clamp_num_field_step(id, current + delta, &print_unit);
        if fine {
            next = (next * 10.0).round() / 10.0;
        }
        let formatted = format_num_field_seed(id, next, &print_unit);
        self.state.update(cx, |state, _| {
            if let Some(field) = state.num_field.as_mut() {
                field.edit.set_text_selected(formatted.clone());
                field.dirty = true;
                field.applied_live = true;
            }
            if id == "opt-crop-angle" {
                state.crop.rotation = next;
            }
        });
        if id == "opt-crop-angle" {
            cx.notify();
        } else {
            self.apply_num_field_value(id, &formatted, cx);
        }
    }

    fn apply_num_field_buffer(&mut self, cx: &mut Context<Self>) {
        // Print dialog fields hold no core history; update them live for preview/unit switches.
        let print_live = self
            .state
            .read(cx)
            .num_field
            .as_ref()
            .filter(|field| field.id.starts_with("print-"))
            .map(|field| (field.id, field.edit.as_str().to_string()));
        if let Some((id, raw)) = print_live {
            self.state.update(cx, |state, _| {
                if let Some(field) = state.num_field.as_mut() {
                    field.applied_live = true;
                }
            });
            self.apply_num_field_value(id, &raw, cx);
            return;
        }
        // Defer document-mutating numeric commits to Enter/Blur (1 undo entry per edit).
        self.state.update(cx, |state, _| {
            if let Some(field) = state.num_field.as_mut() {
                field.applied_live = false;
            }
        });
        cx.notify();
    }

    fn apply_num_field_value(&mut self, id: &'static str, raw: &str, cx: &mut Context<Self>) {
        let Ok(value) = raw.trim().parse::<f64>() else {
            cx.notify();
            return;
        };
        if !value.is_finite() {
            return;
        }
        let result = match id {
            "opt-text-size" | "prop-text-size" => self.set_text_font_size(value, cx),
            "prop-text-line-height" => self.set_text_line_height(value, cx),
            "prop-text-letter-spacing" => self.set_text_letter_spacing(value, cx),
            "opt-tolerance" => self.set_fill_tolerance(value, cx),
            "opt-shape-radius" => self.set_shape_radius(value, cx),
            "opt-stroke-width" => self.set_shape_stroke_width(value, cx),
            "opt-crop-angle" => {
                self.set_crop_rotation(value, cx);
                Ok(())
            }
            "opt-text-stroke-width" => self.set_text_stroke_width_field(value, cx),
            "sel-x" | "sel-y" | "sel-w" | "sel-h" | "sel-r" => {
                self.set_selection_field(id, value, cx)
            }
            "num-x" | "num-y" | "num-r" | "prop-x" | "prop-y" | "prop-w" | "prop-h" | "prop-r" => {
                self.set_transform_field(id, value, cx)
            }
            "print-copies" => {
                let copies = value.round().clamp(1.0, 999.0) as u32;
                self.state
                    .update(cx, |state, _| state.print.copies = copies);
                Ok(())
            }
            "print-margins" => {
                self.set_print_margins(value, cx);
                Ok(())
            }
            "print-width" => {
                self.set_print_size(true, value, cx);
                Ok(())
            }
            "print-height" => {
                self.set_print_size(false, value, cx);
                Ok(())
            }
            "print-scale" => {
                let percent = value.round().clamp(1.0, 1000.0) as u32;
                let (scale_to_fit, current_scale) = {
                    let state = self.state.read(cx);
                    (state.print.scale_to_fit, state.print.scale_percent)
                };
                if scale_to_fit || current_scale != percent {
                    self.state.update(cx, |state, _| {
                        state.print.scale_percent = percent;
                        state.print.scale_to_fit = false;
                    });
                }
                Ok(())
            }
            "layers-opacity" => {
                let percent = value.clamp(0.0, 100.0) / 100.0;
                self.set_selected_layer_opacity(percent, cx)
            }
            "opt-brush-size" => {
                self.set_brush_value(crate::app::tool_settings::BrushField::Size, value, cx);
                Ok(())
            }
            "opt-brush-hardness" => {
                self.set_brush_value(crate::app::tool_settings::BrushField::Hardness, value, cx);
                Ok(())
            }
            "opt-brush-opacity" => {
                self.set_brush_value(crate::app::tool_settings::BrushField::Opacity, value, cx);
                Ok(())
            }
            "opt-brush-flow" => {
                self.set_brush_value(crate::app::tool_settings::BrushField::Flow, value, cx);
                Ok(())
            }
            "opt-brush-smoothing" => {
                self.set_brush_value(crate::app::tool_settings::BrushField::Smoothing, value, cx);
                Ok(())
            }
            _ => Ok(()),
        };
        match result {
            Ok(()) => self.set_status_error(None, cx),
            Err(error) => {
                self.show_action_error(format!("{}: {error}", num_field_error_prefix(id)), cx)
            }
        }
        cx.notify();
    }
}

pub(crate) fn clamp_num_field_step(id: &str, value: f64, print_unit: &str) -> f64 {
    match id {
        "opt-text-size" | "prop-text-size" | "opt-brush-size" => value.clamp(1.0, 2000.0),
        "prop-text-line-height" => value.clamp(0.1, 10.0),
        "prop-text-letter-spacing" => value.clamp(-200.0, 200.0),
        "opt-text-stroke-width" => value.clamp(0.0, 200.0),
        "opt-tolerance" => value.clamp(0.0, 255.0),
        "opt-shape-radius"
        | "opt-brush-hardness"
        | "opt-brush-opacity"
        | "opt-brush-flow"
        | "opt-brush-smoothing"
        | "layers-opacity" => value.clamp(0.0, 100.0),
        "opt-stroke-width" => value.clamp(1.0, 200.0),
        "opt-crop-angle" => value.clamp(-45.0, 45.0),
        "sel-w" | "sel-h" | "prop-w" | "prop-h" => value.max(1.0),
        "print-copies" => value.clamp(1.0, 999.0),
        "print-scale" => value.clamp(1.0, 1000.0),
        "print-margins" => value.max(0.0),
        "print-width" | "print-height" => {
            let min = if print_unit == "px" { 1.0 } else { 0.1 };
            value.max(min)
        }
        _ => value,
    }
}

pub(crate) fn format_num_field_seed(id: &str, value: f64, print_unit: &str) -> String {
    if !value.is_finite() {
        return "0".to_string();
    }
    match id {
        "prop-text-line-height" | "opt-crop-angle" => format_trimmed(value, 1),
        "num-x" | "num-y" | "num-r" | "sel-x" | "sel-y" | "sel-w" | "sel-h" | "sel-r"
            if value.abs() < 100.0 =>
        {
            format_trimmed(value, 2)
        }
        "print-margins" | "print-width" | "print-height" if print_unit != "px" => {
            format_trimmed(value, 2)
        }
        _ => {
            let rounded = value.round();
            let normalized = if rounded == 0.0 { 0.0 } else { rounded };
            format!("{normalized:.0}")
        }
    }
}

fn format_trimmed(value: f64, decimals: usize) -> String {
    let formatted = format!("{value:.decimals$}");
    let trimmed = formatted.trim_end_matches('0').trim_end_matches('.');
    if trimmed.is_empty() || trimmed == "-0" {
        "0".to_string()
    } else {
        trimmed.to_string()
    }
}

/// The status prefix one numeric field's failed commit reports.
fn num_field_error_prefix(id: &str) -> &'static str {
    match id {
        "opt-text-size"
        | "opt-text-stroke-width"
        | "prop-text-size"
        | "prop-text-line-height"
        | "prop-text-letter-spacing" => "Text",
        "opt-shape-radius" | "opt-stroke-width" => "Shape",
        "opt-tolerance" => "Fill",
        "opt-crop-angle" => "Crop",
        "opt-brush-size"
        | "opt-brush-hardness"
        | "opt-brush-opacity"
        | "opt-brush-flow"
        | "opt-brush-smoothing" => "Brush",
        "sel-x" | "sel-y" | "sel-w" | "sel-h" | "sel-r" => "Selection",
        "num-x" | "num-y" | "num-r" | "prop-x" | "prop-y" | "prop-w" | "prop-h" | "prop-r" => {
            "Transform"
        }
        "print-margins" | "print-width" | "print-height" | "print-copies" | "print-scale" => {
            "Print"
        }
        _ => "Field",
    }
}

/// The character an inline numeric field accepts, or `None` for a keystroke
/// that only moves focus or ends the edit. One classifier keeps the row-adopt
/// test and the buffer test from drifting apart.
fn numeric_key(event: &KeyDownEvent) -> Option<String> {
    if crate::input_policy::shortcut_chord(&event.keystroke.modifiers, cfg!(target_os = "macos")) {
        return None;
    }
    let text = event
        .keystroke
        .key_char
        .clone()
        .unwrap_or_else(|| event.keystroke.key.clone());
    let numeric =
        text.chars().count() == 1 && text.chars().all(|c| c.is_ascii_digit() || ".-".contains(c));
    numeric.then_some(text)
}

#[cfg(test)]
mod tests {
    use super::{KeyDownEvent, num_field_error_prefix, numeric_key};
    use gpui_kit::{Keystroke, Modifiers};

    #[test]
    fn every_numeric_field_names_its_own_control_in_errors() {
        assert_eq!(num_field_error_prefix("opt-shape-radius"), "Shape");
        assert_eq!(num_field_error_prefix("opt-stroke-width"), "Shape");
        assert_eq!(num_field_error_prefix("opt-text-size"), "Text");
        assert_eq!(num_field_error_prefix("opt-text-stroke-width"), "Text");
        assert_eq!(num_field_error_prefix("opt-tolerance"), "Fill");
        assert_eq!(num_field_error_prefix("opt-crop-angle"), "Crop");
        assert_eq!(num_field_error_prefix("sel-x"), "Selection");
        assert_eq!(num_field_error_prefix("prop-r"), "Transform");
        assert_eq!(num_field_error_prefix("print-copies"), "Print");
        assert_eq!(num_field_error_prefix("opt-brush-flow"), "Brush");
    }

    fn typed(key: &str, modifiers: Modifiers) -> KeyDownEvent {
        KeyDownEvent {
            keystroke: Keystroke {
                modifiers,
                key: key.to_string(),
                key_char: Some(key.to_string()),
            },
            is_held: false,
            prefer_character_input: false,
        }
    }

    /// A shortcut chord is not numeric input; a bare key still is.
    #[test]
    fn modified_chords_are_not_numeric_input() {
        assert_eq!(
            numeric_key(&typed("5", Modifiers::default())),
            Some("5".to_string())
        );
        for modifiers in [
            Modifiers {
                control: true,
                ..Default::default()
            },
            Modifiers {
                alt: true,
                ..Default::default()
            },
            Modifiers {
                platform: true,
                ..Default::default()
            },
        ] {
            assert_eq!(
                numeric_key(&typed("5", modifiers)),
                None,
                "{modifiers:?} must not type"
            );
        }
    }

    #[test]
    fn num_field_seed_uses_resting_precision_not_raw_f64() {
        use super::format_num_field_seed;

        assert_eq!(
            format_num_field_seed("prop-w", 332.9430157847852, "mm"),
            "333"
        );
        assert_eq!(format_num_field_seed("prop-h", -0.0001, "mm"), "0");
        assert_eq!(format_num_field_seed("prop-r", 45.49, "mm"), "45");
        assert_eq!(format_num_field_seed("num-r", 45.49, "mm"), "45.49");
        assert_eq!(format_num_field_seed("num-r", -180.0, "mm"), "-180");
        assert_eq!(format_num_field_seed("num-x", 12.34, "mm"), "12.34");
        assert_eq!(format_num_field_seed("num-x", 123.45, "mm"), "123");
        assert_eq!(format_num_field_seed("opt-crop-angle", 12.34, "mm"), "12.3");
        assert_eq!(
            format_num_field_seed("prop-text-line-height", 1.4, "mm"),
            "1.4"
        );
        assert_eq!(
            format_num_field_seed("print-width", 210.256, "mm"),
            "210.26"
        );
        assert_eq!(format_num_field_seed("print-width", 210.256, "px"), "210");
    }

    #[test]
    fn num_field_step_clamps_domain_bounds() {
        use super::clamp_num_field_step;

        assert_eq!(
            clamp_num_field_step("prop-text-line-height", 0.0, "mm"),
            0.1
        );
        assert_eq!(
            clamp_num_field_step("prop-text-line-height", 15.0, "mm"),
            10.0
        );
        assert_eq!(clamp_num_field_step("opt-crop-angle", -60.0, "mm"), -45.0);
        assert_eq!(clamp_num_field_step("opt-crop-angle", 60.0, "mm"), 45.0);
        assert_eq!(clamp_num_field_step("opt-brush-size", 0.0, "mm"), 1.0);
        assert_eq!(clamp_num_field_step("opt-tolerance", 300.0, "mm"), 255.0);
        assert_eq!(clamp_num_field_step("layers-opacity", -5.0, "mm"), 0.0);
        assert_eq!(clamp_num_field_step("layers-opacity", 105.0, "mm"), 100.0);
        assert_eq!(clamp_num_field_step("print-copies", 0.0, "mm"), 1.0);
        assert_eq!(clamp_num_field_step("print-copies", 1200.0, "mm"), 999.0);
        assert_eq!(clamp_num_field_step("print-scale", 0.0, "mm"), 1.0);
        assert_eq!(clamp_num_field_step("print-scale", 1500.0, "mm"), 1000.0);
        assert_eq!(clamp_num_field_step("print-width", 0.0, "px"), 1.0);
        assert_eq!(clamp_num_field_step("print-width", 0.0, "mm"), 0.1);
    }
}
