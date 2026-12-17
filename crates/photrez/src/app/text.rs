//! The text tool's in-place editor: typed characters live in UI state and are
//! committed to the layer's `TextData` as one core command when the editor
//! closes (Ctrl+Enter, a canvas click, or a tool switch). Escape cancels and
//! removes the temporary layer, and an empty buffer is discarded on commit.
//! The canvas key context
//! becomes `TextEdit` while the editor is open so tool letter shortcuts do not
//! fire.

use gpui_kit::{Context, KeyDownEvent, Window};
use photrez_core::document::content::LayerType;
use photrez_core::document::layer_params::TextData;
use photrez_core::protocol::Command;

use crate::state::{TextEditSession, ToolId};

use super::App;

const TEXT_UNDO_LIMIT: usize = 100;

impl App {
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
        self.start_text_edit(layer_id, doc_x, doc_y, data, true, cx);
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
                    if !matches!(layer.layer_type, LayerType::Text)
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
        self.start_text_edit(layer_id, doc_x, doc_y, data, false, cx);
    }

    fn start_text_edit(
        &mut self,
        layer_id: String,
        doc_x: f64,
        doc_y: f64,
        data: TextData,
        delete_on_cancel: bool,
        cx: &mut Context<Self>,
    ) {
        let content = data.content.clone();
        self.state.update(cx, |state, _| {
            state.text_edit = Some(TextEditSession {
                layer_id,
                doc_x,
                doc_y,
                content,
                data,
                preview: (0, 0),
                delete_on_cancel,
                undo_stack: Vec::new(),
                redo_stack: Vec::new(),
            });
        });
        cx.notify();
    }

    /// Append/delete text. Returns true when the key was consumed by the
    /// editor. The session contract matches the text overlay: Ctrl+Enter
    /// commits, Escape cancels, and a bare Enter inserts a newline.
    pub(crate) fn text_edit_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        let key = event.keystroke.key.as_str();
        let control = event.keystroke.modifiers.control || event.keystroke.modifiers.platform;
        if control && matches!(key, "z" | "y") {
            let redo = key == "y" || event.keystroke.modifiers.shift;
            let mut changed = false;
            self.state.update(cx, |state, _| {
                let Some(session) = state.text_edit.as_mut() else {
                    return;
                };
                if redo {
                    if let Some(next) = session.redo_stack.pop() {
                        session.undo_stack.push(session.content.clone());
                        session.content = next;
                        changed = true;
                    }
                } else if let Some(previous) = session.undo_stack.pop() {
                    session.redo_stack.push(session.content.clone());
                    session.content = previous;
                    changed = true;
                }
            });
            if changed {
                self.refresh_text_preview(cx);
            }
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
        let mut changed = false;
        self.state.update(cx, |state, _| {
            let Some(session) = state.text_edit.as_mut() else {
                return;
            };
            let previous = session.content.clone();
            match key {
                "backspace" => {
                    session.content.pop();
                    changed = true;
                }
                "enter" => {
                    session.content.push('\n');
                    changed = true;
                }
                "space" => {
                    session.content.push(' ');
                    changed = true;
                }
                _ => {
                    let text = event
                        .keystroke
                        .key_char
                        .clone()
                        .unwrap_or_else(|| event.keystroke.key.clone());
                    if text.chars().count() == 1 && !text.chars().any(char::is_control) {
                        session.content.push_str(&text);
                        changed = true;
                    }
                }
            }
            if changed {
                if session.undo_stack.len() >= TEXT_UNDO_LIMIT {
                    session.undo_stack.remove(0);
                }
                session.undo_stack.push(previous);
                session.redo_stack.clear();
            }
        });
        if changed {
            self.refresh_text_preview(cx);
        }
        self.state.read(cx).text_edit.is_some()
    }

    /// Commit the editor buffer to the layer as one history entry and close.
    /// An empty buffer is discarded together with the temporary layer.
    pub(crate) fn commit_text_edit(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        let Some(session) = self.state.read(cx).text_edit.clone() else {
            return Ok(());
        };
        if session.content.trim().is_empty() {
            return self.cancel_text_edit(cx);
        }
        let doc_id = self.active_doc_id()?;
        let mut data = session.data.clone();
        data.content = session.content.clone();
        if data == session.data {
            self.discard_text_preview();
            self.state.update(cx, |state, _| state.text_edit = None);
            return Ok(());
        }
        // Keep the draft (and its preview) until core accepts the commit:
        // a refused SetLayerParams must leave the typed text available
        // instead of discarding it with the editor already closed.
        self.apply_core_command(
            &doc_id,
            Command::SetLayerParams {
                id: session.layer_id.clone(),
                shape_params: None,
                text_data: Some(data),
            },
            true,
            cx,
        )?;
        self.discard_text_preview();
        self.state.update(cx, |state, _| state.text_edit = None);
        let name: String = session
            .content
            .trim()
            .lines()
            .next()
            .unwrap_or("Text")
            .to_string();
        self.apply_core_command(
            &doc_id,
            Command::Rename {
                id: session.layer_id,
                name,
            },
            true,
            cx,
        )?;
        Ok(())
    }

    /// Escape / cancel: drop the session and remove the temporary layer.
    pub(crate) fn cancel_text_edit(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        let Some(session) = self.state.read(cx).text_edit.clone() else {
            return Ok(());
        };
        let doc_id = self.active_doc_id()?;
        self.discard_text_preview();
        self.state.update(cx, |state, _| state.text_edit = None);
        if !session.delete_on_cancel {
            return Ok(());
        }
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
        // The preview blends into the canvas tiles it reads. A healthy GPU
        // viewport leaves those tiles stale after an edit, and the opaque
        // preview would then hide the edit under its rectangle.
        let stale = self
            .active_document
            .as_ref()
            .is_some_and(|active| active.canvas_stale);
        if stale && let Err(error) = self.refresh_active_canvas(cx) {
            self.set_status_error(Some(format!("Text preview: {error}")), cx);
            return;
        }
        let mut data = session.data.clone();
        data.content = session.content.clone();
        let shot = if data.content.is_empty() {
            None
        } else {
            photrez_core::render::rasterize_text_preview(&data, Some(crate::INTER))
        };
        let size = shot.as_ref().map(|(w, h, _)| (*w, *h)).unwrap_or((0, 0));
        let ox = session.doc_x.round();
        let oy = session.doc_y.round();
        if let Some(active) = self.active_document.as_mut() {
            let retired = active.canvas.discard_preview_patches();
            self.retired_textures.extend(retired);
            if let Some((w, h, rgba)) = shot
                && ox >= 0.0
                && oy >= 0.0
                && let Ok(base) = active.canvas.read_region_rgba(ox as u32, oy as u32, w, h)
            {
                let mut blended = base.clone();
                for (index, pixel) in rgba.as_chunks::<4>().0.iter().enumerate() {
                    let alpha = pixel[3] as u32;
                    let offset = index * 4;
                    for channel in 0..3 {
                        blended[offset + channel] = ((pixel[channel] as u32 * alpha
                            + blended[offset + channel] as u32 * (255 - alpha))
                            / 255) as u8;
                    }
                    blended[offset + 3] = 255;
                }
                let _ = active
                    .canvas
                    .push_scaled_patch(ox as u32, oy as u32, w, h, w, h, &blended);
            }
        }
        self.state.update(cx, |state, _| {
            if let Some(session) = state.text_edit.as_mut() {
                session.preview = size;
            }
        });
        cx.notify();
    }

    /// Drop any pending typing preview patches before a commit or cancel.
    pub(crate) fn discard_text_preview(&mut self) {
        if let Some(active) = self.active_document.as_mut() {
            let retired = active.canvas.discard_preview_patches();
            self.retired_textures.extend(retired);
        }
    }
}
