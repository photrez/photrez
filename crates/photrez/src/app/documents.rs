//! Multi-document tabs: projection, activation and per-tab close.
//!
//! Document truth stays in `SessionRegistry`; this module only decides which
//! session is on screen. The per-document camera is session state: switching
//! away parks it in `tab_cameras`, switching back restores it.

use gpui_kit::Context;

use crate::display::canvas_bridge::CanvasImage;
use crate::services::document::LoadedDocument;
use crate::state::TabRow;

use super::{App, CloseIntent};

#[derive(Clone, PartialEq, Debug, Default, gpui_kit::Action)]
#[action(namespace = photrez, no_json)]
pub(crate) struct NextDocumentTab;

#[derive(Clone, PartialEq, Debug, Default, gpui_kit::Action)]
#[action(namespace = photrez, no_json)]
pub(crate) struct PreviousDocumentTab;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DocumentSwitchMode {
    Standard,
    KeepCrossDocDrag,
}

impl App {
    /// Cycle the open tabs; the ends wrap.
    fn cycle_document_tab(&mut self, step: isize, cx: &mut Context<Self>) {
        let tabs = self.document_tabs.clone();
        if tabs.len() < 2 {
            return;
        }
        let current = self
            .active_document
            .as_ref()
            .and_then(|document| tabs.iter().position(|tab| *tab == document.doc_id));
        let Some(current) = current else {
            return;
        };
        let next = (current as isize + step).rem_euclid(tabs.len() as isize) as usize;
        if let Err(error) = self.activate_document(&tabs[next], cx) {
            self.show_action_error(format!("Tab: {error}"), cx);
        }
    }

    pub(crate) fn next_document_tab_action(&mut self, _: &NextDocumentTab, cx: &mut Context<Self>) {
        self.cycle_document_tab(1, cx);
    }

    pub(crate) fn previous_document_tab_action(
        &mut self,
        _: &PreviousDocumentTab,
        cx: &mut Context<Self>,
    ) {
        self.cycle_document_tab(-1, cx);
    }

    /// Rebuild the tab strip from the open sessions, in tab order.
    pub(crate) fn project_tabs(&mut self, cx: &mut Context<Self>) {
        let active = self
            .active_document
            .as_ref()
            .map(|document| document.doc_id.clone());
        let tabs: Vec<TabRow> = self
            .document_tabs
            .iter()
            .filter_map(|doc_id| {
                let session = self.sessions.get(doc_id)?;
                Some(TabRow {
                    doc_id: doc_id.clone(),
                    name: session.display_name().to_string(),
                    dirty: session.is_dirty(),
                })
            })
            .collect();
        let overflow_visible = tabs.len() >= crate::views::document_tabs::OVERFLOW_AT;
        self.state.update(cx, |state, _| {
            state.tabs = tabs;
            state.active_tab = active;
            if !overflow_visible && state.open_select == Some("tab-overflow") {
                state.open_select = None;
            }
        });
    }

    fn composite_for(&self, doc_id: &str) -> Result<CanvasImage, String> {
        let composite = {
            let loaded = self
                .sessions
                .get(doc_id)
                .ok_or_else(|| "active session is missing".to_string())?
                .loaded_document();
            let content = loaded.content_snapshot();
            photrez_core::render::compositor::composite_view_with_font_data(
                content,
                &loaded.document,
                Some(crate::INTER),
            )
            .map_err(|error| error.to_string())?
        };
        CanvasImage::from_rgba(composite.width, composite.height, composite.pixels)
            .map_err(|error| format!("{error:?}"))
    }

    /// Put an already-open document on screen, parking the current camera.
    pub(crate) fn activate_document(
        &mut self,
        doc_id: &str,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        self.activate_document_with_mode(doc_id, DocumentSwitchMode::Standard, cx)
    }

    pub(crate) fn activate_document_with_mode(
        &mut self,
        doc_id: &str,
        mode: DocumentSwitchMode,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if self
            .active_document
            .as_ref()
            .is_some_and(|document| document.doc_id == doc_id)
        {
            return Ok(());
        }
        if self.sessions.get(doc_id).is_none() {
            return Err("that document is not open".to_string());
        }
        // A healthy GPU viewport composes the switched tab next frame, so the
        // CPU base stays a placeholder until a refusal asks for it.
        let gpu_healthy = self.gpu_viewport.healthy();
        let canvas = if gpu_healthy {
            let content = self
                .sessions
                .get(doc_id)
                .ok_or_else(|| "that document is not open".to_string())?
                .loaded_document()
                .content_snapshot();
            CanvasImage::placeholder(
                content.width.max(1.0) as u32,
                content.height.max(1.0) as u32,
            )
        } else {
            self.composite_for(doc_id)?
        };
        let preserved_drag = match mode {
            DocumentSwitchMode::KeepCrossDocDrag => self.canvas_cross_doc_drag.take(),
            DocumentSwitchMode::Standard => None,
        };
        self.clear_navigator_preview();
        self.cancel_zoom_animation();
        self.cancel_canvas_gesture(cx);
        self.commit_num_field(cx);
        self.crop_commit_edit(cx);
        self.cancel_color_picker_for_document_change(cx);
        if self.state.read(cx).text_edit.is_some() {
            // A refused commit keeps the draft open; do not switch away from it.
            if let Err(error) = self.commit_text_edit(cx) {
                if preserved_drag.is_some() {
                    self.clear_layer_drag_and_hover(cx);
                }
                return Err(error);
            }
        }
        self.cancel_color_picker_for_document_change(cx);
        let camera = self.tab_cameras.remove(doc_id).flatten();
        if let Some(previous) = self.active_document.as_ref() {
            self.tab_cameras
                .insert(previous.doc_id.clone(), previous.camera);
        }
        // The installed canvas is a placeholder while the GPU is healthy, so a
        // stale equal-key projection must rebuild after a refusal.
        if gpu_healthy {
            self.projection_key = None;
        }
        let display_name = self
            .sessions
            .get(doc_id)
            .map(|session| session.display_name().to_string())
            .unwrap_or_else(|| doc_id.to_string());
        let retired = self.active_document.replace(super::ActiveDocument {
            doc_id: doc_id.to_string(),
            canvas,
            canvas_stale: gpu_healthy,
            camera,
        });
        if let Some(retired) = retired {
            self.retired_textures.extend(retired.canvas.into_textures());
        }
        self.state.update(cx, |state, _| {
            state.document_name = display_name;
            state.document_id = Some(doc_id.to_string());
            state.has_document = true;
            state.status_error = None;
        });
        self.reset_transient_for_active_document(cx);
        if let Some(mut drag) = preserved_drag {
            drag.switched_to_target = true;
            drag.hover_doc_point = None;
            self.canvas_cross_doc_drag = Some(drag);
            self.apply_canvas_cursor(None, cx);
        }
        self.project_layers(cx);
        self.project_history(cx);
        self.project_tabs(cx);
        self.refresh_smart_text_size(cx);
        cx.notify();
        Ok(())
    }

    /// A document change invalidates interactive state that is addressed in
    /// document coordinates. Crop is re-seeded for the new page, and a stale
    /// frame or undo stack never crosses documents.
    pub(crate) fn reset_transient_for_active_document(&mut self, cx: &mut Context<Self>) {
        self.commit_num_field(cx);
        self.reset_font_preview(cx);
        self.crop_drag = None;
        self.crop_straighten_document_id = None;
        self.crop_nudge_burst = None;
        self.move_nudge_burst = None;
        self.selection_edit_mode = false;
        self.clear_brush_anchor();
        // A rotation drag captures the old document's selection. Committing it
        // after a switch could rotate the wrong document.
        self.cancel_selection_rotation(cx);
        self.cancel_selection_move(cx);
        self.cancel_slider_preview(cx);
        let Some((width, height)) = self
            .active_document
            .as_ref()
            .map(|document| document.canvas.dimensions())
        else {
            self.state.update(cx, |state, _| {
                state.clear_transient_popovers();
                state.crop.edit = None;
                state.crop.hidden_preview = None;
            });
            return;
        };
        let crop_active = self.state.read(cx).active_tool == crate::state::ToolId::Crop;
        self.state.update(cx, |state, _| {
            state.clear_transient_popovers();
            state.crop.rect =
                crop_active.then_some([0.0, 0.0, f64::from(width), f64::from(height)]);
            state.crop.edit = None;
            state.crop.hidden_preview = None;
            state.crop.history.clear();
            state.crop.redo.clear();
            state.crop.offset = (0.0, 0.0);
            state.crop.rotation = 0.0;
            state.selection_drag = None;
            state.hud = None;
        });
    }

    /// Close one tab. A dirty tab opens the same save/discard prompt as a
    /// dirty document close; the prompt's discard/save actions close this tab.
    pub(crate) fn close_document_tab(&mut self, doc_id: &str, cx: &mut Context<Self>) -> bool {
        if self
            .active_document
            .as_ref()
            .is_some_and(|document| document.doc_id == doc_id)
            && !self.commit_text_before_io("Close", cx)
        {
            return false;
        }
        let Some(session) = self.sessions.get(doc_id) else {
            return false;
        };
        if session.is_dirty() {
            if self
                .active_document
                .as_ref()
                .is_some_and(|document| document.doc_id != doc_id)
                && let Err(error) = self.activate_document(doc_id, cx)
            {
                self.show_action_error(format!("Tab: {error}"), cx);
                return false;
            }
            self.pending_close = Some(CloseIntent::Tab {
                doc_id: doc_id.to_string(),
            });
            self.state.update(cx, |state, _| {
                state.open_dialog(crate::state::DialogId::DirtyClose);
            });
            cx.notify();
            return false;
        }
        self.close_document_tab_unchecked(doc_id, cx)
    }

    /// Close a tab without a dirty check; the save/discard prompt already made
    /// the decision.
    pub(crate) fn close_document_tab_unchecked(
        &mut self,
        doc_id: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(index) = self.document_tabs.iter().position(|tab| tab == doc_id) else {
            return false;
        };
        if self.sessions.get(doc_id).is_none() {
            return false;
        }
        if self
            .canvas_cross_doc_drag
            .as_ref()
            .is_some_and(|drag| drag.source_doc_id == doc_id)
            || self
                .canvas_cross_doc_candidate
                .as_ref()
                .is_some_and(|candidate| candidate.source_doc_id == doc_id)
        {
            self.cancel_canvas_cross_doc_drag(cx);
        }
        if self
            .active_document
            .as_ref()
            .is_some_and(|document| document.doc_id == doc_id)
        {
            self.prepare_active_document_close(cx);
        }
        if self.sessions.discard(doc_id).is_err() {
            return false;
        }
        self.viewport_cache.evict_document(doc_id);
        self.gpu_viewport.evict_document(doc_id);
        self.evict_layer_thumb_cache(doc_id);
        self.paint_job_generations
            .retain(|(cached_doc, _), _| cached_doc != doc_id);
        self.paint_as_is_adjustments
            .retain(|(cached_doc, ..)| cached_doc != doc_id);
        self.document_tabs.remove(index);
        self.tab_cameras.remove(doc_id);
        if self
            .active_document
            .as_ref()
            .is_some_and(|document| document.doc_id == doc_id)
        {
            // Only the active document owns the Navigator preview.
            self.clear_navigator_preview();
            if let Some(retired) = self.active_document.take() {
                self.retired_textures.extend(retired.canvas.into_textures());
            }
            let next = self
                .document_tabs
                .get(index.min(self.document_tabs.len().saturating_sub(1)))
                .cloned();
            if let Some(next) = next {
                if let Err(error) = self.activate_document(&next, cx) {
                    self.show_action_error(format!("Tab: {error}"), cx);
                }
            } else {
                self.retired_textures
                    .extend(self.layer_thumbs.drain(..).flatten());
                self.state.update(cx, |state, _| {
                    state.has_document = false;
                    state.document_id = None;
                    state.document_name.clear();
                    state.autosave_status = crate::state::AutosaveStatus::Idle;
                    state.layers.clear();
                    state.layer_flags.clear();
                    state.history.clear();
                    state.selected_layers.clear();
                    state.paint_target_core_id = None;
                    state.selection_drag = None;
                    state.hud = None;
                    state.crop.rect = None;
                    state.crop.hidden_preview = None;
                    state.crop.history.clear();
                    state.crop.redo.clear();
                    state.crop.offset = (0.0, 0.0);
                    state.crop.rotation = 0.0;
                });
            }
        }
        self.project_tabs(cx);
        cx.notify();
        true
    }

    /// Drop in-flight gestures and transient editors of the closing document.
    fn prepare_active_document_close(&mut self, cx: &mut Context<Self>) {
        self.cancel_canvas_gesture(cx);
        let _ = self.cancel_text_edit(cx);
        self.clear_brush_anchor();
        self.state.update(cx, |state, _| {
            state.clear_transient_popovers();
            state.color_picker = None;
            state.rename_layer = None;
            state.num_field = None;
            state.crop.edit = None;
            state.crop.edit_dirty = false;
            state.selected_shape = None;
            state.selection_drag = None;
            state.hud = None;
        });
    }

    /// Reorder one tab by document id; the active document does not change.
    pub(crate) fn move_document_tab(
        &mut self,
        from: &str,
        to: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        if from == to {
            return false;
        }
        let (Some(from_index), Some(to_index)) = (
            self.document_tabs.iter().position(|tab| tab == from),
            self.document_tabs.iter().position(|tab| tab == to),
        ) else {
            return false;
        };
        let moved = self.document_tabs.remove(from_index);
        self.document_tabs.insert(to_index, moved);
        self.project_tabs(cx);
        cx.notify();
        true
    }

    #[cfg(test)]
    pub(crate) fn open_tab_ids_for_test(&self) -> Vec<String> {
        self.document_tabs.clone()
    }

    /// Test-fixture convenience: a white "Untitled" document in a new tab.
    #[cfg(test)]
    pub(crate) fn create_document(
        &mut self,
        width: u32,
        height: u32,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        self.create_new_named_document(
            "Untitled".to_string(),
            width,
            height,
            crate::state::NewDocBackground::White,
            cx,
        )
    }

    /// The New Document dialog's Create action: one Background layer named
    /// exactly as the form says, filled white or left transparent.
    /// The document is marked dirty so closing it
    /// prompts for a save path.
    pub(crate) fn create_new_named_document(
        &mut self,
        name: String,
        width: u32,
        height: u32,
        background: crate::state::NewDocBackground,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(1);
        if width == 0 || height == 0 || width > 16_384 || height > 16_384 {
            return Err("document dimensions must be 1..=16384".to_string());
        }
        if self.document_tabs.len() >= super::cross_doc::MAX_DOCUMENTS {
            return Err(format!(
                "Workspace full: close a document first (max {})",
                super::cross_doc::MAX_DOCUMENTS
            ));
        }
        let id = format!("native-doc-{}", NEXT.fetch_add(1, Ordering::Relaxed));
        let fill = match background {
            crate::state::NewDocBackground::White => 255u8,
            crate::state::NewDocBackground::Transparent => 0u8,
        };
        let rgba = vec![fill; width as usize * height as usize * 4];
        let loaded =
            LoadedDocument::seeded_background(id.clone(), name, width, height, rgba.clone())
                .map_err(|error| format!("cannot create the document: {error}"))?;
        let canvas =
            CanvasImage::from_rgba(width, height, rgba).map_err(|error| format!("{error:?}"))?;
        self.install_document(loaded, canvas, None, cx)?;
        self.project_tabs(cx);
        self.state.update(cx, |state, _| state.active_dialog = None);
        cx.notify();
        Ok(())
    }

    /// A Quick Preset on the empty workspace card: a blank white document
    /// named after the preset and sized from the same table the card draws.
    pub(crate) fn create_preset_document(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some((name, width, height)) = crate::views::empty_state::preset_document(index) else {
            return;
        };
        if let Err(error) = self.create_new_named_document(
            name.to_string(),
            width,
            height,
            crate::state::NewDocBackground::White,
            cx,
        ) {
            self.state
                .update(cx, |state, _| state.status_error = Some(error));
            cx.notify();
        }
    }

    /// Install a one-layer Background document for a mounted test. The
    /// Layers row, its eye/lock controls and the Properties banner then read
    /// core state exactly as the mounted panels read it. The document starts
    /// clean.
    #[cfg(test)]
    pub(crate) fn install_test_document(&mut self, cx: &mut Context<Self>) {
        let (width, height, rgba) = crate::services::document::blank_white_document();
        let name = self.state.read(cx).document_name.clone();
        let Ok(loaded) = LoadedDocument::seeded_background(
            "test-document".to_owned(),
            name,
            width,
            height,
            rgba,
        ) else {
            return;
        };
        let Ok(canvas) = CanvasImage::from_rgba(
            width,
            height,
            vec![255; width as usize * height as usize * 4],
        ) else {
            return;
        };
        if let Err(error) = self.install_document(loaded, canvas, None, cx) {
            eprintln!("photrez: the test document was not installed: {error}");
        }
    }

    #[cfg(test)]
    pub(crate) fn active_tab_id_for_test(&self) -> Option<String> {
        self.active_document
            .as_ref()
            .map(|document| document.doc_id.clone())
    }
}
