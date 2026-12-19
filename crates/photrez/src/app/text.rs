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
            self.text_edit_undo(redo, cx);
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

    /// Undo (or redo) inside the live text session; true when the buffer changed.
    pub(crate) fn text_edit_undo(&mut self, redo: bool, cx: &mut Context<Self>) -> bool {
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
        changed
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
        let mut data = session.data.clone();
        data.content = session.content.clone();
        let shot = if data.content.is_empty() {
            None
        } else {
            photrez_core::render::rasterize_text_preview(&data, Some(crate::INTER))
        };
        let size = shot.as_ref().map(|(w, h, _)| (*w, *h)).unwrap_or((0, 0));
        if self.gpu_viewport.healthy() {
            // The GPU frame substitutes this draft, so a CPU patch would only shadow it.
            self.discard_text_preview();
        } else {
            self.refresh_text_preview_cpu(&session.layer_id, &session.data, &data, cx);
        }
        self.state.update(cx, |state, _| {
            if let Some(session) = state.text_edit.as_mut() {
                session.preview = size;
            }
        });
        cx.notify();
    }

    /// Composite the draft in one tile-aligned region and push it as a preview patch.
    fn refresh_text_preview_cpu(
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
