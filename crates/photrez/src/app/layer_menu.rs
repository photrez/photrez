//! The Layers rows' context menu: open/close plus the target bookkeeping the
//! menu needs. The items themselves are rendered by the view side from live
//! state at render time, so a menu open across a selection change still reads
//! the document as it is.

use gpui_kit::Context;
use photrez_core::document::content::LayerType;

use super::App;

impl App {
    /// Anchor the menu to the window position and the clicked layer's core
    /// id. A click on an unselected row selects it first; a click on a row
    /// that is already part of a multi selection keeps the selection.
    pub(crate) fn open_layer_context_menu(
        &mut self,
        core_id: &str,
        at: (f32, f32),
        cx: &mut Context<Self>,
    ) {
        self.clear_brush_anchor();
        let editing_other_layer = self
            .state
            .read(cx)
            .text_edit
            .as_ref()
            .is_some_and(|session| session.layer_id != core_id);
        if editing_other_layer {
            match self.commit_text_edit(cx) {
                Ok(()) => self.set_status_error(None, cx),
                Err(error) => {
                    self.set_status_error(Some(format!("Text: {error}")), cx);
                    return;
                }
            }
        }
        let selection_changed = self.state.update(cx, |state, _| {
            let row_id = state
                .layers
                .iter()
                .find(|row| row.core_id.as_deref() == Some(core_id))
                .map(|row| row.id);
            let Some(row_id) = row_id else {
                return false;
            };
            let changed = !state.selected_layers.contains(&row_id);
            if changed {
                state.selected_layers = vec![row_id];
                state.selected_layer = row_id;
            }
            state.layer_context_menu = Some((at.0, at.1, core_id.to_string()));
            changed
        });
        if selection_changed {
            self.project_layers(cx);
        }
        // Type-gated menu rows read the projected selection type. Refresh only
        // that field: reprojecting would fold the primary row into a marquee
        // selection the user did not make.
        let sessions = &self.sessions;
        let layer_type = self
            .active_document
            .as_ref()
            .map(|document| document.doc_id.clone())
            .and_then(|doc_id| {
                sessions.get(&doc_id).and_then(|session| {
                    session
                        .loaded_document()
                        .content_snapshot()
                        .layers
                        .iter()
                        .find(|layer| layer.id == core_id)
                        .map(|layer| match layer.layer_type {
                            LayerType::Raster => "raster",
                            LayerType::Shape => "shape",
                            LayerType::Text => "text",
                            _ => "other",
                        })
                })
            });
        if let Some(layer_type) = layer_type {
            self.state.update(cx, |state, _| {
                state.selected_layer_type = Some(layer_type.to_string());
            });
        }
        cx.notify();
    }

    pub(crate) fn close_layer_context_menu(&mut self, cx: &mut Context<Self>) {
        self.state
            .update(cx, |state, _| state.layer_context_menu = None);
        cx.notify();
    }
}
