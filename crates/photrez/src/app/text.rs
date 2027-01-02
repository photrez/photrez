//! The text tool's in-place editor: typed characters live in UI state and are
//! committed to the layer's `TextData` as one core command when the editor
//! closes (Ctrl+Enter, a canvas click, or a tool switch). Escape cancels and
//! removes the temporary layer, and an empty buffer is discarded on commit.
//! The canvas key context
//! becomes `TextEdit` while the editor is open so tool letter shortcuts do not
//! fire.

use std::sync::Arc;

use gpui_kit::{Context, KeyDownEvent, Window};
use photrez_core::document::content::{DocumentView, LayerType, PtzLayer, Transform2D};
use photrez_core::document::layer_params::TextData;
use photrez_core::protocol::Command;

use crate::state::{TextEditSession, ToolId};

use super::App;

/// Sorted system plus bundled font families, loaded once.
pub(crate) fn font_families() -> &'static [String] {
    static FAMILIES: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
    FAMILIES.get_or_init(|| photrez_core::render::available_font_families(Some(crate::INTER)))
}

const TEXT_UNDO_LIMIT: usize = 100;

enum TextEditStartMode {
    NewLayer,
    ExistingAtEnd,
    ExistingSelectAll,
}

impl App {
    pub(crate) fn begin_new_text_edit(
        &mut self,
        layer_id: String,
        insert_index: usize,
        doc_x: f64,
        doc_y: f64,
        data: TextData,
        cx: &mut Context<Self>,
    ) {
        if let Err(error) = self.ensure_canvas_current(cx) {
            self.set_status_error(Some(format!("Text: {error}")), cx);
        }
        self.start_text_edit(
            layer_id,
            Some(insert_index),
            (doc_x, doc_y),
            data,
            TextEditStartMode::NewLayer,
            cx,
        );
    }

    #[cfg(test)]
    pub(crate) fn begin_text_edit(
        &mut self,
        layer_id: String,
        doc_x: f64,
        doc_y: f64,
        data: TextData,
        cx: &mut Context<Self>,
    ) {
        if let Err(error) = self.ensure_canvas_current(cx) {
            self.set_status_error(Some(format!("Text: {error}")), cx);
        }
        self.start_text_edit(
            layer_id,
            None,
            (doc_x, doc_y),
            data,
            TextEditStartMode::NewLayer,
            cx,
        );
    }

    /// Open a layer row's double-click target: text layers open their in-place
    /// editor (the way the 0.1 build starts a text edit from the row), every
    /// other layer opens the rename prompt. A locked layer keeps rename.
    pub(crate) fn open_layer_row_double_click(
        &mut self,
        core_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text_layer = self.active_doc_id().ok().and_then(|doc_id| {
            self.sessions
                .get(&doc_id)
                .map(|session| session.loaded_document().content_snapshot())
                .and_then(|content| content.layers.iter().find(|layer| layer.id == core_id))
                .and_then(|layer| {
                    if !layer.visible
                        || !matches!(layer.layer_type, LayerType::Text)
                        || layer.locked
                        || layer.is_background == Some(true)
                    {
                        return None;
                    }
                    layer
                        .text_data
                        .clone()
                        .map(|data| (layer.id.clone(), layer.transform.x, layer.transform.y, data))
                })
        });
        if let Some((id, x, y, data)) = text_layer {
            self.select_canvas_tool(ToolId::Text, cx);
            self.begin_text_edit_existing(id, x, y, data, cx);
        } else {
            self.begin_rename_layer(core_id, window, cx);
        }
    }

    /// The editable text layer with this core id, if the hit layer is text.
    pub(crate) fn text_layer_for_edit(&self, core_id: &str) -> Option<PtzLayer> {
        let doc_id = self.active_document.as_ref()?.doc_id.clone();
        let content = self
            .sessions
            .get(&doc_id)?
            .loaded_document()
            .content_snapshot();
        content
            .layers
            .iter()
            .find(|layer| layer.id == core_id)
            .filter(|layer| {
                layer.visible
                    && matches!(layer.layer_type, LayerType::Text)
                    && layer.text_data.is_some()
                    && !layer.locked
                    && layer.is_background != Some(true)
            })
            .map(|layer| layer.as_ref().clone())
    }

    /// Open an edit session on a layer that already exists. Cancel drops the
    /// buffer without deleting the layer.
    pub(crate) fn begin_text_edit_existing(
        &mut self,
        layer_id: String,
        doc_x: f64,
        doc_y: f64,
        data: TextData,
        cx: &mut Context<Self>,
    ) {
        self.start_text_edit(
            layer_id,
            None,
            (doc_x, doc_y),
            data,
            TextEditStartMode::ExistingAtEnd,
            cx,
        );
    }

    /// Open an edit session on an existing text layer with all text selected (double-click re-edit).
    pub(crate) fn begin_text_edit_existing_selected(
        &mut self,
        layer_id: String,
        doc_x: f64,
        doc_y: f64,
        data: TextData,
        cx: &mut Context<Self>,
    ) {
        self.start_text_edit(
            layer_id,
            None,
            (doc_x, doc_y),
            data,
            TextEditStartMode::ExistingSelectAll,
            cx,
        );
    }

    fn start_text_edit(
        &mut self,
        layer_id: String,
        insert_index: Option<usize>,
        doc_origin: (f64, f64),
        data: TextData,
        mode: TextEditStartMode,
        cx: &mut Context<Self>,
    ) {
        let (doc_x, doc_y) = doc_origin;
        let delete_on_cancel = matches!(mode, TextEditStartMode::NewLayer);
        let select_all = matches!(mode, TextEditStartMode::ExistingSelectAll);
        let content = data.content.clone();
        let caret = content.len();
        // An Area session's overlay box is the requested box, not the ink.
        let preview = if data.box_mode == photrez_core::document::layer_params::TextBoxMode::Area {
            (
                data.box_width.max(1.0).ceil() as u32,
                data.box_height.max(1.0).ceil() as u32,
            )
        } else {
            // Point text measures its ink now, not a 24x24 hit box.
            photrez_core::render::rasterize_text_preview(&data, Some(crate::INTER))
                .map(|(width, height, _)| (width, height))
                .unwrap_or((0, 0))
        };
        let original_data = data.clone();
        self.state.update(cx, |state, _| {
            state.text_edit = Some(TextEditSession {
                layer_id,
                doc_x,
                doc_y,
                content,
                data,
                original_data,
                insert_index,
                caret,
                selection_anchor: (select_all && caret > 0).then_some(0),
                preview,
                delete_on_cancel,
                undo_stack: Vec::new(),
                redo_stack: Vec::new(),
            });
        });
        cx.notify();
    }

    /// Keys for the in-place editor; true when the editor consumed the key.
    pub(crate) fn text_edit_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        let key = event.keystroke.key.as_str();
        let modifiers = &event.keystroke.modifiers;
        let control = crate::input_policy::secondary(modifiers, cfg!(target_os = "macos"));
        let shift = modifiers.shift;
        if control && matches!(key, "z" | "y") {
            let redo = key == "y" || shift;
            self.text_edit_undo(redo, cx);
            return true;
        }
        if control && key == "a" {
            self.text_edit_select_all(cx);
            return true;
        }
        if control && key == "v" {
            self.text_edit_paste(cx);
            return true;
        }
        if control && key == "c" {
            self.text_edit_copy(cx);
            return true;
        }
        if control && key == "x" {
            self.text_edit_cut(cx);
            return true;
        }
        if key == "escape" {
            let _ = self.cancel_text_edit(cx);
            return true;
        }
        if key == "enter" && control {
            let _ = self.commit_text_edit(cx);
            return true;
        }
        match key {
            "up" | "down" => self.text_edit_move_line(key == "down", shift, cx),
            "left" | "right" if control => self.text_edit_move_word(key == "right", shift, cx),
            "left" | "right" | "home" | "end" => self.text_edit_move_caret(key, shift, cx),
            "backspace" if control => {
                self.text_edit_move_word(false, true, cx);
                self.text_edit_delete(false, cx);
            }
            "delete" if control => {
                self.text_edit_move_word(true, true, cx);
                self.text_edit_delete(true, cx);
            }
            "backspace" => self.text_edit_delete(false, cx),
            "delete" => self.text_edit_delete(true, cx),
            "enter" => self.text_edit_insert("\n", cx),
            "space" => self.text_edit_insert(" ", cx),
            _ => {
                let typed = event
                    .keystroke
                    .key_char
                    .clone()
                    .unwrap_or_else(|| event.keystroke.key.clone());
                // A chord key must never reach the buffer as text.
                if !control
                    && !modifiers.alt
                    && typed.chars().count() == 1
                    && !typed.chars().any(char::is_control)
                {
                    self.text_edit_insert(&typed, cx);
                }
            }
        }
        self.state.read(cx).text_edit.is_some()
    }

    /// Apply one edit, recording undo only when the content changed.
    fn text_edit_update(
        &mut self,
        cx: &mut Context<Self>,
        edit: impl FnOnce(&mut TextEditSession),
    ) {
        let mut changed = false;
        self.state.update(cx, |state, _| {
            let Some(session) = state.text_edit.as_mut() else {
                return;
            };
            let before = session.content.clone();
            edit(session);
            changed = session.content != before;
            if changed {
                if session.undo_stack.len() >= TEXT_UNDO_LIMIT {
                    session.undo_stack.remove(0);
                }
                session.undo_stack.push(before);
                session.redo_stack.clear();
            }
        });
        if changed {
            self.state.update(cx, |state, _| {
                if let Some(session) = state.text_edit.as_mut() {
                    session.selection_anchor = session
                        .selection_anchor
                        .map(|anchor| anchor.min(session.content.len()));
                }
            });
            let len = self
                .state
                .read(cx)
                .text_edit
                .as_ref()
                .map_or(0, |session| session.content.len());
            self.text_edit_drag_anchor = self.text_edit_drag_anchor.map(|anchor| anchor.min(len));
            self.refresh_text_preview(cx);
        }
        cx.notify();
    }

    fn text_edit_insert(&mut self, text: &str, cx: &mut Context<Self>) {
        self.text_edit_update(cx, |session| insert_text(session, text));
    }

    fn text_edit_delete(&mut self, forward: bool, cx: &mut Context<Self>) {
        self.text_edit_update(cx, |session| delete_text(session, forward));
    }

    fn text_edit_move_caret(&mut self, key: &str, extend: bool, cx: &mut Context<Self>) {
        self.text_edit_update(cx, |session| move_caret(session, key, extend));
    }

    /// The session's lines at the layer's own metrics, for caret math.
    fn text_edit_lines(
        &self,
        cx: &Context<Self>,
    ) -> Option<Vec<photrez_core::render::TextLineMetrics>> {
        let session = self.state.read(cx).text_edit.as_ref()?;
        let mut data = session.data.clone();
        data.content = session.content.clone();
        photrez_core::render::layout_text(&data, Some(crate::INTER))
    }

    /// Up/Down keep the caret's x and land on the nearest boundary of the next line.
    fn text_edit_move_line(&mut self, down: bool, extend: bool, cx: &mut Context<Self>) {
        let Some(lines) = self.text_edit_lines(cx) else {
            return;
        };
        let Some(session) = self.state.read(cx).text_edit.as_ref() else {
            return;
        };
        let Some((line_index, x)) = caret_xy(&lines, session.caret) else {
            return;
        };
        let target = if down {
            line_index + 1
        } else {
            match line_index.checked_sub(1) {
                Some(index) => index,
                None => return,
            }
        };
        let Some(line) = lines.get(target) else {
            return;
        };
        let caret = caret_at_x(line, x);
        self.text_edit_update(cx, |session| {
            if extend {
                session.selection_anchor.get_or_insert(session.caret);
            } else {
                session.selection_anchor = None;
            }
            session.caret = caret;
        });
    }

    /// Ctrl+Left/Right jump a whole word.
    fn text_edit_move_word(&mut self, forward: bool, extend: bool, cx: &mut Context<Self>) {
        self.text_edit_update(cx, |session| {
            let target = if forward {
                word_right(&session.content, session.caret)
            } else {
                word_left(&session.content, session.caret)
            };
            if extend {
                session.selection_anchor.get_or_insert(session.caret);
            } else {
                session.selection_anchor = None;
            }
            session.caret = target;
        });
    }

    /// The text-local point of a window position, in the layer's own metrics.
    fn text_edit_local_point(
        &self,
        position: gpui_kit::Point<gpui_kit::Pixels>,
        cx: &Context<Self>,
    ) -> Option<(f32, f32)> {
        let session = self.state.read(cx).text_edit.as_ref()?;
        let bounds = self.canvas_bounds.get()?;
        let (doc_w, doc_h) = self.active_document_size().ok()?;
        let viewport_w: f32 = bounds.size.width.into();
        let viewport_h: f32 = bounds.size.height.into();
        let (page_x, page_y, page_w, _) = crate::display::canvas_bridge::camera_placement(
            viewport_w,
            viewport_h,
            doc_w as f32,
            doc_h as f32,
            self.active_camera(),
        )?;
        if page_w <= 0.0 {
            return None;
        }
        let zoom = page_w / doc_w as f32;
        let transform = if session.insert_index.is_some() {
            None
        } else {
            self.selected_layer_for_cursor(cx)
                .ok()
                .filter(|(_, layer)| layer.id == session.layer_id)
                .map(|(_, layer)| layer.transform)
        };
        let doc_x = f64::from((f32::from(position.x) - f32::from(bounds.origin.x) - page_x) / zoom);
        let doc_y = f64::from((f32::from(position.y) - f32::from(bounds.origin.y) - page_y) / zoom);
        if let Some(transform) = transform.as_ref() {
            let local = crate::app::transform_geometry::document_to_layer_local(
                doc_x,
                doc_y,
                transform,
                f64::from(session.preview.0),
                f64::from(session.preview.1),
            );
            return Some((local.x as f32, local.y as f32));
        }
        Some((
            (doc_x - session.doc_x) as f32,
            (doc_y - session.doc_y) as f32,
        ))
    }

    /// A press in the editor places the caret; a double-click selects the word.
    pub(crate) fn text_edit_pointer_down(
        &mut self,
        position: gpui_kit::Point<gpui_kit::Pixels>,
        click_count: usize,
        cx: &mut Context<Self>,
    ) {
        let Some(point) = self.text_edit_local_point(position, cx) else {
            return;
        };
        let Some(lines) = self.text_edit_lines(cx) else {
            return;
        };
        let caret = caret_at_point(&lines, point);
        if click_count >= 2 {
            let Some(content) = self
                .state
                .read(cx)
                .text_edit
                .as_ref()
                .map(|session| session.content.clone())
            else {
                return;
            };
            let (start, end) = word_bounds(&content, caret);
            self.text_edit_drag_anchor = None;
            self.text_edit_update(cx, |session| {
                session.selection_anchor = Some(start);
                session.caret = end;
            });
            return;
        }
        self.text_edit_drag_anchor = Some(caret);
        self.text_edit_update(cx, |session| {
            session.selection_anchor = None;
            session.caret = caret;
        });
    }

    /// A held drag extends the block selection from the press.
    pub(crate) fn text_edit_pointer_move(
        &mut self,
        position: gpui_kit::Point<gpui_kit::Pixels>,
        cx: &mut Context<Self>,
    ) {
        let Some(anchor) = self.text_edit_drag_anchor else {
            return;
        };
        let Some(point) = self.text_edit_local_point(position, cx) else {
            return;
        };
        let Some(lines) = self.text_edit_lines(cx) else {
            return;
        };
        let caret = caret_at_point(&lines, point);
        self.text_edit_update(cx, |session| {
            session.selection_anchor = Some(anchor);
            session.caret = caret;
        });
    }

    pub(crate) fn text_edit_pointer_up(&mut self) {
        self.text_edit_drag_anchor = None;
    }

    fn text_edit_select_all(&mut self, cx: &mut Context<Self>) {
        self.text_edit_update(cx, |session| {
            session.selection_anchor = Some(0);
            session.caret = session.content.len();
        });
    }

    fn text_edit_paste(&mut self, cx: &mut Context<Self>) {
        let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) else {
            return;
        };
        let text = sanitized_paste(&text);
        if text.is_empty() {
            return;
        }
        self.text_edit_insert(&text, cx);
    }

    /// The selected text, or nothing when the caret alone is active.
    fn selected_text(&self, cx: &Context<Self>) -> Option<String> {
        let session = self.state.read(cx).text_edit.as_ref()?;
        let (start, end) = selection_range(session)?;
        Some(session.content[start..end].to_string())
    }

    fn text_edit_copy(&mut self, cx: &mut Context<Self>) {
        if let Some(text) = self.selected_text(cx) {
            cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(text));
        }
    }

    fn text_edit_cut(&mut self, cx: &mut Context<Self>) {
        let Some(text) = self.selected_text(cx) else {
            return;
        };
        cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(text));
        self.text_edit_update(cx, |session| {
            if let Some((start, end)) = selection_range(session) {
                session.content.replace_range(start..end, "");
                session.caret = start;
                session.selection_anchor = None;
            }
        });
    }

    /// Undo (or redo) inside the live text session; true when the buffer changed.
    pub(crate) fn text_edit_undo(&mut self, redo: bool, cx: &mut Context<Self>) -> bool {
        let mut changed = false;
        self.state.update(cx, |state, _| {
            let Some(session) = state.text_edit.as_mut() else {
                return;
            };
            let restored = if redo {
                let next = session.redo_stack.pop();
                if next.is_some() {
                    session.undo_stack.push(session.content.clone());
                }
                next
            } else {
                let previous = session.undo_stack.pop();
                if previous.is_some() {
                    session.redo_stack.push(session.content.clone());
                }
                previous
            };
            if let Some(restored) = restored {
                session.content = restored;
                session.caret = session.content.len();
                session.selection_anchor = None;
                changed = true;
            }
        });
        if changed {
            let len = self
                .state
                .read(cx)
                .text_edit
                .as_ref()
                .map_or(0, |session| session.content.len());
            self.text_edit_drag_anchor = self.text_edit_drag_anchor.map(|anchor| anchor.min(len));
            self.refresh_text_preview(cx);
        }
        changed
    }

    /// Commit an open text session once the primary selection leaves its layer.
    pub(crate) fn commit_text_edit_if_selection_left(&mut self, cx: &mut Context<Self>) {
        let left = {
            let state = self.state.read(cx);
            state.text_edit.as_ref().is_some_and(|session| {
                if session.insert_index.is_some() {
                    return false;
                }
                let text_row = state
                    .layers
                    .iter()
                    .find(|row| row.core_id.as_deref() == Some(session.layer_id.as_str()))
                    .map(|row| row.id);
                let Some(text_row) = text_row else {
                    return true;
                };
                state.selected_layer != text_row || !state.selected_layers.contains(&text_row)
            })
        };
        if left {
            let _ = self.commit_text_edit(cx);
        }
    }

    /// Commit the editor buffer to the layer as one history entry and close.
    /// An empty buffer is discarded together with the temporary layer.
    pub(crate) fn commit_text_edit(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        self.text_edit_drag_anchor = None;
        let Some(session) = self.state.read(cx).text_edit.clone() else {
            return Ok(());
        };
        if session.content.trim().is_empty() {
            return self.cancel_text_edit(cx);
        }
        let doc_id = self.active_doc_id()?;
        let mut data = session.data.clone();
        data.content = session.content.clone();
        if session.insert_index.is_none() && data == session.original_data {
            self.discard_text_preview();
            self.state.update(cx, |state, _| state.text_edit = None);
            return Ok(());
        }
        // A recorded edit must be drawable: keep the draft when it produces no ink.
        let Some((raster_w, raster_h, _)) =
            photrez_core::render::rasterize_text_preview(&data, Some(crate::INTER))
        else {
            return Err("Text: the text has no drawable ink".to_string());
        };
        if let Some(insert_index) = session.insert_index {
            let line = session.content.trim().lines().next().unwrap_or("Text");
            let name: String = if line.chars().count() > 24 {
                format!("{}...", line.chars().take(24).collect::<String>())
            } else {
                line.to_string()
            };
            let (layer_width, layer_height) =
                if data.box_mode == photrez_core::document::layer_params::TextBoxMode::Area {
                    (data.box_width.max(1.0), data.box_height.max(1.0))
                } else {
                    (f64::from(raster_w), f64::from(raster_h))
                };
            let layer_id = session.layer_id.clone();
            self.apply_core_command(
                &doc_id,
                Command::AddLayer {
                    id: layer_id.clone(),
                    name,
                    width: layer_width,
                    height: layer_height,
                    index: insert_index,
                    x: Some(session.doc_x),
                    y: Some(session.doc_y),
                    layer_type: Some(LayerType::Text),
                    shape_params: None,
                    text_data: Some(data),
                },
                true,
                cx,
            )?;
            self.project_layers_with_selection(Some(layer_id.as_str()), cx);
            self.discard_text_preview();
            self.state.update(cx, |state, _| state.text_edit = None);
            return Ok(());
        }
        // Auto-rename only newly created text layers; re-editing keeps custom names.
        let name = if session.delete_on_cancel {
            let line = session.content.trim().lines().next().unwrap_or("Text");
            let truncated: String = if line.chars().count() > 24 {
                format!("{}...", line.chars().take(24).collect::<String>())
            } else {
                line.to_string()
            };
            Some(truncated)
        } else {
            None
        };
        self.apply_core_command(
            &doc_id,
            Command::SetLayerParams {
                id: session.layer_id,
                shape_params: None,
                text_data: Some(data),
                name,
            },
            true,
            cx,
        )?;
        self.discard_text_preview();
        self.state.update(cx, |state, _| state.text_edit = None);
        Ok(())
    }

    /// Escape / cancel: drop the session, revert draft style, and avoid polluting history.
    pub(crate) fn cancel_text_edit(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        self.text_edit_drag_anchor = None;
        let Some(session) = self.state.read(cx).text_edit.clone() else {
            return Ok(());
        };
        self.discard_text_preview();
        self.state.update(cx, |state, _| state.text_edit = None);
        self.sync_text_defaults(&session.original_data, cx);
        if !session.delete_on_cancel || session.insert_index.is_some() {
            cx.notify();
            return Ok(());
        }
        let doc_id = self.active_doc_id()?;
        self.apply_core_command(
            &doc_id,
            Command::DeleteLayer {
                id: session.layer_id,
            },
            true,
            cx,
        )
    }

    #[cfg(test)]
    pub(crate) fn text_edit_content_for_test(&self, cx: &gpui_kit::App) -> Option<String> {
        self.state
            .read(cx)
            .text_edit
            .as_ref()
            .map(|session| session.content.clone())
    }

    #[cfg(test)]
    pub(crate) fn text_edit_preview_for_test(&self, cx: &gpui_kit::App) -> Option<(u32, u32)> {
        self.state
            .read(cx)
            .text_edit
            .as_ref()
            .map(|session| session.preview)
    }

    #[cfg(test)]
    pub(crate) fn text_edit_caret_for_test(
        &self,
        cx: &gpui_kit::App,
    ) -> Option<(usize, Option<usize>)> {
        self.state
            .read(cx)
            .text_edit
            .as_ref()
            .map(|session| (session.caret, session.selection_anchor))
    }

    #[cfg(test)]
    pub(crate) fn text_layer_id_for_test(&self) -> Option<String> {
        let doc_id = self.active_document.as_ref()?.doc_id.clone();
        let content = self
            .sessions
            .get(&doc_id)?
            .loaded_document()
            .content_snapshot();
        content
            .layers
            .iter()
            .find(|layer| layer.text_data.is_some())
            .map(|layer| layer.id.clone())
    }

    #[cfg(test)]
    pub(crate) fn text_layer_data_for_test(
        &self,
    ) -> Option<photrez_core::document::layer_params::TextData> {
        let doc_id = self.active_document.as_ref()?.doc_id.clone();
        let content = self
            .sessions
            .get(&doc_id)?
            .loaded_document()
            .content_snapshot();
        content
            .layers
            .iter()
            .find_map(|layer| layer.text_data.clone())
    }

    #[cfg(test)]
    pub(crate) fn text_layer_content_for_test(&self, layer_id: &str) -> Option<String> {
        let doc_id = self.active_document.as_ref()?.doc_id.clone();
        let content = self
            .sessions
            .get(&doc_id)?
            .loaded_document()
            .content_snapshot();
        content
            .layers
            .iter()
            .find(|layer| layer.id == layer_id)
            .and_then(|layer| layer.text_data.as_ref())
            .map(|data| data.content.clone())
    }
}

impl App {
    /// Repaint the typing session through the document rasterizer into the
    /// live display canvas. The buffer stays in UI state, so no history entry
    /// is recorded; the patch is dropped on commit or cancel.
    pub(crate) fn refresh_text_preview(&mut self, cx: &mut Context<Self>) {
        let Some(session) = self.state.read(cx).text_edit.clone() else {
            return;
        };
        let mut data = session.data.clone();
        data.content = session.content.clone();
        let shot = if data.content.is_empty() {
            None
        } else {
            photrez_core::render::rasterize_text_preview(&data, Some(crate::INTER))
        };
        let size = match (session.data.box_mode.clone(), shot.as_ref()) {
            // An Area session shows the box it was drawn in.
            (photrez_core::document::layer_params::TextBoxMode::Area, _) => (
                session.data.box_width.max(1.0).ceil() as u32,
                session.data.box_height.max(1.0).ceil() as u32,
            ),
            (_, Some((width, height, _))) => (*width, *height),
            (_, None) => (0, 0),
        };
        if self.gpu_viewport.healthy() {
            // The GPU frame substitutes this draft, so a CPU patch would only shadow it.
            self.discard_text_preview();
        } else if let Some(insert_index) = session.insert_index {
            self.refresh_new_text_draft_cpu(
                &session.layer_id,
                insert_index,
                (session.doc_x, session.doc_y),
                &session.original_data,
                &data,
                cx,
            );
        } else {
            self.refresh_layer_draft_cpu(&session.layer_id, &session.original_data, &data, cx);
        }
        self.state.update(cx, |state, _| {
            if let Some(session) = state.text_edit.as_mut() {
                session.preview = size;
            }
        });
        cx.notify();
    }

    pub(crate) fn refresh_new_text_draft_cpu(
        &mut self,
        layer_id: &str,
        insert_index: usize,
        origin: (f64, f64),
        committed: &TextData,
        draft: &TextData,
        cx: &mut Context<Self>,
    ) {
        let stale = self
            .active_document
            .as_ref()
            .is_some_and(|active| active.canvas_stale);
        if stale && let Err(error) = self.refresh_active_canvas(cx) {
            self.set_status_error(Some(format!("Text preview: {error}")), cx);
            return;
        }
        let Some(doc_id) = self
            .active_document
            .as_ref()
            .map(|active| active.doc_id.clone())
        else {
            return;
        };
        let (canvas, tile_size) = self
            .active_document
            .as_ref()
            .map(|active| (active.canvas.dimensions(), active.canvas.tile_size()))
            .unwrap_or_default();
        let transform = Transform2D {
            x: origin.0,
            y: origin.1,
            scale_x: 1.0,
            scale_y: 1.0,
            rotation: 0.0,
            flip_h: false,
            flip_v: false,
        };
        let composite = text_preview_region(&transform, committed, draft, canvas, tile_size)
            .and_then(|region| {
                let loaded = self.sessions.get(&doc_id)?.loaded_document();
                let snapshot = loaded.content_snapshot();
                let mut layers: Vec<Arc<PtzLayer>> = snapshot.layers.to_vec();
                let mut preview_text = draft.clone();
                if preview_text.content.trim().is_empty() {
                    preview_text.content.clear();
                }
                let synthetic = PtzLayer {
                    id: layer_id.to_string(),
                    name: "Text".to_string(),
                    width: 1.0,
                    height: 1.0,
                    transform,
                    opacity: 1.0,
                    blend_mode: photrez_core::document::content::BlendMode::Normal,
                    visible: true,
                    locked: false,
                    lock_transparency: None,
                    lock_position: None,
                    lock_rotation: None,
                    is_background: None,
                    layer_type: LayerType::Text,
                    shape_params: None,
                    text_data: Some(preview_text),
                    has_adjustments: None,
                    basic_adjustment: None,
                    resource_id: None,
                    mask: None,
                    clipping_mask: None,
                };
                let pos = insert_index.min(layers.len());
                layers.insert(pos, Arc::new(synthetic));
                let view = DocumentView {
                    id: snapshot.id,
                    name: snapshot.name,
                    width: snapshot.width,
                    height: snapshot.height,
                    layers: &layers,
                    selection: snapshot.selection,
                };
                photrez_core::render::compositor::composite_view_in_region_with_font_data(
                    view,
                    &loaded.document,
                    Some(crate::INTER),
                    region,
                )
                .ok()
            });
        let Some(active) = self.active_document.as_mut() else {
            return;
        };
        let retired = active.canvas.discard_preview_patches();
        self.retired_textures.extend(retired);
        let Some(composite) = composite else {
            return;
        };
        if let Ok(retired) = active.canvas.upsert_preview_patch(
            composite.region.x,
            composite.region.y,
            composite.region.width,
            composite.region.height,
            &composite.pixels,
        ) {
            self.retired_textures.extend(retired);
        }
    }

    /// Composite a draft in one tile-aligned region and push it as a preview patch.
    pub(crate) fn refresh_layer_draft_cpu(
        &mut self,
        layer_id: &str,
        committed: &TextData,
        draft: &TextData,
        cx: &mut Context<Self>,
    ) {
        let stale = self
            .active_document
            .as_ref()
            .is_some_and(|active| active.canvas_stale);
        if stale && let Err(error) = self.refresh_active_canvas(cx) {
            self.set_status_error(Some(format!("Text preview: {error}")), cx);
            return;
        }
        let Some(doc_id) = self
            .active_document
            .as_ref()
            .map(|active| active.doc_id.clone())
        else {
            return;
        };
        let (canvas, tile_size) = self
            .active_document
            .as_ref()
            .map(|active| (active.canvas.dimensions(), active.canvas.tile_size()))
            .unwrap_or_default();
        let Some(transform) = self
            .sessions
            .get(&doc_id)
            .map(|session| session.loaded_document().content_snapshot())
            .and_then(|snapshot| {
                snapshot
                    .layers
                    .iter()
                    .find(|layer| layer.id == layer_id)
                    .map(|layer| layer.transform.clone())
            })
        else {
            return;
        };
        let composite = text_preview_region(&transform, committed, draft, canvas, tile_size)
            .and_then(|region| {
                let loaded = self.sessions.get(&doc_id)?.loaded_document();
                let snapshot = loaded.content_snapshot();
                let mut layers: Vec<Arc<PtzLayer>> = snapshot.layers.to_vec();
                let index = layers.iter().position(|layer| layer.id == layer_id)?;
                let mut edited = layers[index].as_ref().clone();
                // The compositor rejects whitespace ink; empty content takes its clear path.
                let mut preview_text = draft.clone();
                if preview_text.content.trim().is_empty() {
                    preview_text.content.clear();
                }
                edited.text_data = Some(preview_text);
                layers[index] = Arc::new(edited);
                let view = DocumentView {
                    id: snapshot.id,
                    name: snapshot.name,
                    width: snapshot.width,
                    height: snapshot.height,
                    layers: &layers,
                    selection: snapshot.selection,
                };
                photrez_core::render::compositor::composite_view_in_region_with_font_data(
                    view,
                    &loaded.document,
                    Some(crate::INTER),
                    region,
                )
                .ok()
            });
        let Some(active) = self.active_document.as_mut() else {
            return;
        };
        let retired = active.canvas.discard_preview_patches();
        self.retired_textures.extend(retired);
        let Some(composite) = composite else {
            return;
        };
        if let Ok(retired) = active.canvas.upsert_preview_patch(
            composite.region.x,
            composite.region.y,
            composite.region.width,
            composite.region.height,
            &composite.pixels,
        ) {
            self.retired_textures.extend(retired);
            #[cfg(test)]
            self.preview_pushes.set(self.preview_pushes.get() + 1);
        }
    }

    /// Composite a live shape color draft into a CPU preview patch without touching core history.
    pub(crate) fn refresh_shape_draft_cpu(
        &mut self,
        layer_id: &str,
        draft: &photrez_core::document::layer_params::ShapeParams,
        cx: &mut Context<Self>,
    ) {
        let stale = self
            .active_document
            .as_ref()
            .is_some_and(|active| active.canvas_stale);
        if stale && let Err(error) = self.refresh_active_canvas(cx) {
            self.set_status_error(Some(format!("Shape preview: {error}")), cx);
            return;
        }
        let Some(doc_id) = self
            .active_document
            .as_ref()
            .map(|active| active.doc_id.clone())
        else {
            return;
        };
        let (canvas_w, canvas_h) = self
            .active_document
            .as_ref()
            .map(|active| active.canvas.dimensions())
            .unwrap_or_default();
        if canvas_w == 0 || canvas_h == 0 {
            return;
        }
        let region = photrez_core::render::compositor::CompositeRegion {
            x: 0,
            y: 0,
            width: canvas_w,
            height: canvas_h,
        };
        let composite = self.sessions.get(&doc_id).and_then(|session| {
            let loaded = session.loaded_document();
            let snapshot = loaded.content_snapshot();
            let mut layers: Vec<Arc<PtzLayer>> = snapshot.layers.to_vec();
            let index = layers.iter().position(|layer| layer.id == layer_id)?;
            let mut edited = layers[index].as_ref().clone();
            edited.shape_params = Some(draft.clone());
            layers[index] = Arc::new(edited);
            let view = DocumentView {
                id: snapshot.id,
                name: snapshot.name,
                width: snapshot.width,
                height: snapshot.height,
                layers: &layers,
                selection: snapshot.selection,
            };
            photrez_core::render::compositor::composite_view_in_region_with_font_data(
                view,
                &loaded.document,
                Some(crate::INTER),
                region,
            )
            .ok()
        });
        let Some(active) = self.active_document.as_mut() else {
            return;
        };
        let retired = active.canvas.discard_preview_patches();
        self.retired_textures.extend(retired);
        let Some(composite) = composite else {
            return;
        };
        if let Ok(retired) = active.canvas.upsert_preview_patch(
            composite.region.x,
            composite.region.y,
            composite.region.width,
            composite.region.height,
            &composite.pixels,
        ) {
            self.retired_textures.extend(retired);
            #[cfg(test)]
            self.preview_pushes.set(self.preview_pushes.get() + 1);
        }
    }

    /// Drop any pending typing preview patches before a commit or cancel.
    pub(crate) fn discard_text_preview(&mut self) {
        if let Some(active) = self.active_document.as_mut() {
            let retired = active.canvas.discard_preview_patches();
            self.retired_textures.extend(retired);
        }
    }
}

/// The box-mode patch shared by the bar, the inspector and a live session.
pub(crate) fn apply_text_box_mode(
    data: &mut photrez_core::document::layer_params::TextData,
    area: bool,
) {
    use photrez_core::document::layer_params::TextBoxMode;
    if area {
        data.box_mode = TextBoxMode::Area;
        if data.box_width <= 0.0 {
            data.box_width = 200.0;
        }
        if data.box_height <= 0.0 {
            data.box_height = (data.font_size * data.line_height).max(1.0);
        }
    } else {
        data.box_mode = TextBoxMode::Point;
        data.box_width = 0.0;
        data.box_height = 0.0;
    }
}

/// The line index and x of a caret byte offset.
fn caret_xy(lines: &[photrez_core::render::TextLineMetrics], caret: usize) -> Option<(usize, f32)> {
    for (index, line) in lines.iter().enumerate() {
        if caret >= line.start && caret <= line.end {
            return Some((index, line.caret_x(caret)));
        }
    }
    lines
        .last()
        .map(|line| (lines.len() - 1, line.caret_x(caret)))
}

/// The nearest caret byte offset in one line for an x.
fn caret_at_x(line: &photrez_core::render::TextLineMetrics, target_x: f32) -> usize {
    let mut best = line.start;
    let mut best_distance = f32::INFINITY;
    for (offset, x) in &line.carets {
        let distance = (x - target_x).abs();
        if distance < best_distance {
            best_distance = distance;
            best = *offset;
        }
    }
    best
}

/// The caret nearest a text-local point: the line under y, the boundary under x.
fn caret_at_point(lines: &[photrez_core::render::TextLineMetrics], point: (f32, f32)) -> usize {
    let index = lines
        .iter()
        .rposition(|line| line.top <= point.1)
        .unwrap_or(0);
    lines.get(index).map_or(0, |line| caret_at_x(line, point.0))
}

fn word_left(content: &str, caret: usize) -> usize {
    let mut index = caret.min(content.len());
    while index > 0 {
        let previous = previous_boundary(content, index);
        if !content[previous..index].chars().all(char::is_whitespace) {
            break;
        }
        index = previous;
    }
    while index > 0 {
        let previous = previous_boundary(content, index);
        if content[previous..index].chars().all(char::is_whitespace) {
            break;
        }
        index = previous;
    }
    index
}

fn word_right(content: &str, caret: usize) -> usize {
    let mut index = caret.min(content.len());
    while index < content.len() {
        let next = next_boundary(content, index);
        if content[index..next].chars().all(char::is_whitespace) {
            break;
        }
        index = next;
    }
    while index < content.len() {
        let next = next_boundary(content, index);
        if !content[index..next].chars().all(char::is_whitespace) {
            break;
        }
        index = next;
    }
    index
}

/// The word under a caret as a byte span, or an empty span between spaces.
fn word_bounds(content: &str, caret: usize) -> (usize, usize) {
    let caret = caret.min(content.len());
    let mut start = caret;
    let mut end = caret;
    while start > 0 {
        let previous = previous_boundary(content, start);
        if content[previous..start].chars().all(char::is_whitespace) {
            break;
        }
        start = previous;
    }
    while end < content.len() {
        let next = next_boundary(content, end);
        if content[end..next].chars().all(char::is_whitespace) {
            break;
        }
        end = next;
    }
    (start, end)
}

/// Clipboard text as the buffer accepts it: LF newlines and no other controls.
fn sanitized_paste(text: &str) -> String {
    text.replace("\r\n", "\n")
        .replace('\r', "\n")
        .chars()
        .filter(|character| !character.is_control() || *character == '\n')
        .collect()
}

/// The selected byte span, `None` when the caret alone is active.
fn selection_range(session: &TextEditSession) -> Option<(usize, usize)> {
    let anchor = session.selection_anchor?;
    (anchor != session.caret).then(|| (anchor.min(session.caret), anchor.max(session.caret)))
}

fn previous_boundary(content: &str, caret: usize) -> usize {
    content[..caret]
        .char_indices()
        .next_back()
        .map(|(index, _)| index)
        .unwrap_or(0)
}

fn next_boundary(content: &str, caret: usize) -> usize {
    content[caret..]
        .chars()
        .next()
        .map(|character| caret + character.len_utf8())
        .unwrap_or(content.len())
}

fn line_start(content: &str, caret: usize) -> usize {
    content[..caret].rfind('\n').map_or(0, |index| index + 1)
}

fn line_end(content: &str, caret: usize) -> usize {
    content[caret..]
        .find('\n')
        .map_or(content.len(), |index| caret + index)
}

/// Replace the selection (or insert at the caret); the caret lands after it.
fn insert_text(session: &mut TextEditSession, text: &str) {
    let (start, end) = selection_range(session).unwrap_or((session.caret, session.caret));
    let mut content = String::with_capacity(session.content.len() + text.len());
    content.push_str(&session.content[..start]);
    content.push_str(text);
    content.push_str(&session.content[end..]);
    session.content = content;
    session.caret = start + text.len();
    session.selection_anchor = None;
}

fn delete_text(session: &mut TextEditSession, forward: bool) {
    let range = selection_range(session).or_else(|| {
        if forward {
            (session.caret < session.content.len()).then(|| {
                (
                    session.caret,
                    next_boundary(&session.content, session.caret),
                )
            })
        } else {
            (session.caret > 0).then(|| {
                (
                    previous_boundary(&session.content, session.caret),
                    session.caret,
                )
            })
        }
    });
    let Some((start, end)) = range else {
        return;
    };
    let mut content = String::with_capacity(session.content.len());
    content.push_str(&session.content[..start]);
    content.push_str(&session.content[end..]);
    session.content = content;
    session.caret = start;
    session.selection_anchor = None;
}

fn move_caret(session: &mut TextEditSession, key: &str, extend: bool) {
    let target = match key {
        "left" => match selection_range(session) {
            Some((start, _)) if !extend => start,
            _ => previous_boundary(&session.content, session.caret),
        },
        "right" => match selection_range(session) {
            Some((_, end)) if !extend => end,
            _ => next_boundary(&session.content, session.caret),
        },
        "home" => line_start(&session.content, session.caret),
        "end" => line_end(&session.content, session.caret),
        _ => session.caret,
    };
    if extend {
        session.selection_anchor.get_or_insert(session.caret);
    } else {
        session.selection_anchor = None;
    }
    session.caret = target;
}

/// The draft's text box unioned with the committed one, transformed, clipped and tile-aligned.
fn text_preview_region(
    transform: &Transform2D,
    committed: &TextData,
    draft: &TextData,
    canvas: (u32, u32),
    tile_size: u32,
) -> Option<photrez_core::render::compositor::CompositeRegion> {
    let mut rect: Option<(f64, f64, f64, f64)> = None;
    for data in [committed, draft] {
        let Some((width, height, _)) =
            photrez_core::render::rasterize_text_preview(data, Some(crate::INTER))
        else {
            continue;
        };
        // The composite applies the layer transform, so the region must too.
        let next = crate::app::transform_geometry::layer_aabb(
            transform,
            f64::from(width),
            f64::from(height),
        );
        rect = Some(match rect {
            Some(rect) => (
                rect.0.min(next.0),
                rect.1.min(next.1),
                (rect.0 + rect.2).max(next.0 + next.2) - rect.0.min(next.0),
                (rect.1 + rect.3).max(next.1 + next.3) - rect.1.min(next.1),
            ),
            None => next,
        });
    }
    let (x, y, width, height) = rect?;
    let left = x.max(0.0).min(f64::from(canvas.0)) as u32;
    let top = y.max(0.0).min(f64::from(canvas.1)) as u32;
    let right = (x + width).max(0.0).min(f64::from(canvas.0)).ceil() as u32;
    let bottom = (y + height).max(0.0).min(f64::from(canvas.1)).ceil() as u32;
    if right <= left || bottom <= top {
        return None;
    }
    // The preview patch replaces whole base tiles, so its region must too.
    let tile = tile_size.max(1);
    let left = left / tile * tile;
    let top = top / tile * tile;
    let right = right.div_ceil(tile) * tile;
    let bottom = bottom.div_ceil(tile) * tile;
    Some(photrez_core::render::compositor::CompositeRegion {
        x: left.min(canvas.0),
        y: top.min(canvas.1),
        width: right.min(canvas.0) - left.min(canvas.0),
        height: bottom.min(canvas.1) - top.min(canvas.1),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(content: &str) -> TextData {
        TextData {
            content: content.to_string(),
            font_family: "Arial".to_string(),
            font_size: 24.0,
            ..Default::default()
        }
    }

    fn transform(x: f64, y: f64) -> Transform2D {
        Transform2D {
            x,
            y,
            scale_x: 1.0,
            scale_y: 1.0,
            rotation: 0.0,
            flip_h: false,
            flip_v: false,
        }
    }

    fn edit_session(content: &str) -> TextEditSession {
        TextEditSession {
            layer_id: "layer".to_string(),
            doc_x: 0.0,
            doc_y: 0.0,
            content: content.to_string(),
            data: TextData::default(),
            original_data: TextData::default(),
            insert_index: None,
            caret: content.len(),
            selection_anchor: None,
            preview: (0, 0),
            delete_on_cancel: false,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
        }
    }

    #[test]
    fn line_navigation_keeps_the_nearest_column() {
        let lines = vec![
            photrez_core::render::TextLineMetrics {
                start: 0,
                end: 3,
                top: 0.0,
                baseline: 10.0,
                carets: vec![(0, 0.0), (1, 10.0), (2, 20.0), (3, 30.0)],
            },
            photrez_core::render::TextLineMetrics {
                start: 4,
                end: 7,
                top: 20.0,
                baseline: 30.0,
                carets: vec![(4, 0.0), (5, 10.0), (6, 20.0), (7, 30.0)],
            },
        ];
        assert_eq!(caret_xy(&lines, 3), Some((0, 30.0)));
        assert_eq!(caret_at_x(&lines[1], 30.0), 7);
        assert_eq!(caret_at_point(&lines, (28.0, 25.0)), 7);
        assert_eq!(caret_at_point(&lines, (12.0, 25.0)), 5);
    }

    #[test]
    fn word_motion_stops_at_boundaries() {
        let content = "one two";
        assert_eq!(word_left(content, 7), 4);
        assert_eq!(word_right(content, 4), 7);
        assert_eq!(word_right(content, 0), 4, "past the word and its gap");
        assert_eq!(word_bounds(content, 5), (4, 7));
    }

    #[test]
    fn pasted_text_is_normalized_and_stripped_of_controls() {
        assert_eq!(sanitized_paste("a\r\nb\rc\u{0}d"), "a\nb\ncd");
    }

    #[test]
    fn caret_steps_over_whole_characters() {
        let mut session = edit_session("aé");
        move_caret(&mut session, "left", false);
        assert_eq!(session.caret, 1, "é is two bytes and is not split");
        move_caret(&mut session, "right", false);
        assert_eq!(session.caret, 3);
    }

    #[test]
    fn a_selection_is_replaced_by_typing_and_deleted_by_delete() {
        let mut session = edit_session("hello");
        session.selection_anchor = Some(0);
        session.caret = 5;
        insert_text(&mut session, "hi");
        assert_eq!(session.content, "hi");
        assert_eq!(session.caret, 2);
        assert_eq!(session.selection_anchor, None);

        session.selection_anchor = Some(0);
        session.caret = 2;
        delete_text(&mut session, true);
        assert_eq!(session.content, "");
    }

    #[test]
    fn delete_removes_the_character_after_the_caret() {
        let mut session = edit_session("abc");
        session.caret = 1;
        delete_text(&mut session, true);
        assert_eq!(session.content, "ac");
        assert_eq!(session.caret, 1);
    }

    #[test]
    fn home_and_end_stay_on_the_current_line() {
        let mut session = edit_session("one\ntwo");
        session.caret = 6;
        move_caret(&mut session, "home", false);
        assert_eq!(session.caret, 4);
        move_caret(&mut session, "end", false);
        assert_eq!(session.caret, 7);
    }

    #[test]
    fn shift_extends_the_selection_from_the_caret() {
        let mut session = edit_session("abc");
        session.caret = 2;
        move_caret(&mut session, "left", true);
        assert_eq!(session.caret, 1);
        assert_eq!(session.selection_anchor, Some(2));
        move_caret(&mut session, "left", false);
        assert_eq!(session.caret, 1);
        assert_eq!(session.selection_anchor, None);
    }

    #[test]
    fn the_preview_region_clips_and_aligns_to_the_tile_grid() {
        let committed = text("text");
        let draft = text("text");
        let region =
            text_preview_region(&transform(-10.0, -4.0), &committed, &draft, (100, 80), 32)
                .expect("a partly visible draft has a region");
        assert_eq!((region.x, region.y), (0, 0));
        assert!(region.x.is_multiple_of(32) && region.y.is_multiple_of(32));
        assert!(region.width <= 100 && region.height <= 80);
        assert!(
            region.x + region.width == 100 || (region.x + region.width).is_multiple_of(32),
            "the region ends on a tile edge or the canvas edge"
        );

        let edge = text_preview_region(&transform(95.0, 75.0), &committed, &draft, (100, 80), 32)
            .expect("an overflowing draft keeps its visible part");
        assert!(edge.x.is_multiple_of(32) && edge.y.is_multiple_of(32));
        assert!(edge.x + edge.width <= 100 && edge.y + edge.height <= 80);

        let long = text("WWWWWWWWWWWW");
        let mut scaled = transform(0.0, 0.0);
        scaled.scale_x = 2.0;
        scaled.rotation = 90.0;
        let rotated = text_preview_region(&scaled, &long, &long, (1024, 1024), 32)
            .expect("a rotated draft has a region");
        let plain = text_preview_region(&transform(0.0, 0.0), &long, &long, (1024, 1024), 32)
            .expect("an untransformed draft has a region");
        assert!(
            rotated.height > plain.height,
            "the region follows the transformed bounds: {rotated:?} vs {plain:?}"
        );

        assert!(
            text_preview_region(&transform(500.0, 500.0), &committed, &draft, (100, 80), 32)
                .is_none(),
            "a fully outside draft patches nothing"
        );
    }

    #[test]
    fn a_fractional_right_edge_rounds_outward() {
        let long = text("WWWW");
        let (width, _, _) = photrez_core::render::rasterize_text_preview(&long, Some(crate::INTER))
            .expect("the draft rasterizes");
        let mut fractional = transform(0.0, 0.0);
        fractional.scale_x = 32.75 / f64::from(width);
        let region = text_preview_region(&fractional, &long, &long, (100, 100), 32)
            .expect("the draft has a region");
        assert!(
            region.x + region.width >= 33,
            "a fractional right edge rounds outward: {region:?}"
        );
    }
}
