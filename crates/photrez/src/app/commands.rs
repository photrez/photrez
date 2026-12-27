//! Document commands: open, save, save as, export, print. Filesystem and
//! platform work goes through the services.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui_kit::{AppContext as _, Context, PathPromptOptions, Window};

use super::{
    App, CloseDocument, ExportDocument, NewDocumentAction, OpenDocument, PrintDocument,
    SaveDocument, SaveDocumentAs, SaveTargetFormat, ToggleSidePanelsAction, resolve_save_path,
    save_format_for_source,
};
use crate::display::canvas_bridge::CanvasImage;
use crate::services::document::LoadedDocument;
use crate::services::error::ServiceError;
use crate::services::image_files::{self, ImageFormat};
use crate::services::print::{
    DMPAPER_USER, MAX_CUSTOM_PAPER_MM, PaperSize, PrintCancellation, PrintError, PrintRequest,
    PrintSettings,
};
use photrez_core::document::content::LayerType;

/// Fallback paper presets: (name, Windows DMPAPER index, width mm, height mm).
pub(crate) const PRINT_PAPERS: &[(&str, i16, f64, f64)] = &[
    ("A4", 9, 210.0, 297.0),
    ("Letter", 1, 215.9, 279.4),
    ("Legal", 5, 215.9, 355.6),
    ("A5", 11, 148.0, 210.0),
];

const DMPAPER_A4: i16 = 9;
const MIN_PRINTABLE_SPAN_MM: f64 = 1.0;

pub(crate) fn active_print_papers(print: &crate::state::PrintState) -> Vec<PaperSize> {
    if print.papers_error.is_none()
        && let Some(list) = &print.papers
        && !list.is_empty()
    {
        return list.clone();
    }
    PRINT_PAPERS
        .iter()
        .map(|&(name, index, width_mm, height_mm)| PaperSize {
            name: name.to_string(),
            index,
            width_mm,
            height_mm,
        })
        .collect()
}

pub(crate) fn selected_print_paper(print: &crate::state::PrintState) -> PaperSize {
    let mut papers = active_print_papers(print);
    let idx = print.paper.min(papers.len() - 1);
    papers.swap_remove(idx)
}

pub(crate) fn oriented_paper_mm(paper: &PaperSize, landscape: bool) -> (f64, f64) {
    let (short_mm, long_mm) = if paper.width_mm > paper.height_mm {
        (paper.height_mm, paper.width_mm)
    } else {
        (paper.width_mm, paper.height_mm)
    };
    if landscape {
        (long_mm, short_mm)
    } else {
        (short_mm, long_mm)
    }
}

pub(crate) fn max_print_margin_mm(page_width_mm: f64, page_height_mm: f64) -> f64 {
    ((page_width_mm.min(page_height_mm) - MIN_PRINTABLE_SPAN_MM) / 2.0).max(0.0)
}

pub(crate) fn resolve_paper_index(prior_name: Option<&str>, papers: &[PaperSize]) -> usize {
    if let Some(prior) = prior_name
        && let Some(idx) = papers
            .iter()
            .position(|p| p.name.eq_ignore_ascii_case(prior))
    {
        return idx;
    }
    if let Some(idx) = papers
        .iter()
        .position(|p| p.name.eq_ignore_ascii_case("A4") || p.index == DMPAPER_A4)
    {
        return idx;
    }
    0
}

pub(crate) fn apply_print_papers(
    print: &mut crate::state::PrintState,
    papers: Option<Vec<PaperSize>>,
    error: Option<String>,
) {
    let prior_name = selected_print_paper(print).name;
    let valid_papers = papers.map(|list| {
        list.into_iter()
            .filter(|size| {
                let valid_dims = size.width_mm.is_finite()
                    && size.height_mm.is_finite()
                    && size.width_mm > 0.0
                    && size.height_mm > 0.0;
                let within_custom_limit = size.index != DMPAPER_USER
                    || (size.width_mm <= MAX_CUSTOM_PAPER_MM
                        && size.height_mm <= MAX_CUSTOM_PAPER_MM);
                valid_dims && within_custom_limit
            })
            .collect()
    });
    print.papers = valid_papers;
    print.papers_error = error;
    let next_papers = active_print_papers(print);
    print.paper = resolve_paper_index(Some(&prior_name), &next_papers);
    let selected = &next_papers[print.paper];
    let (page_w, page_h) = oriented_paper_mm(selected, print.landscape);
    print.margins_mm = print
        .margins_mm
        .clamp(0.0, max_print_margin_mm(page_w, page_h));
}
use crate::services::save_stream::SaveStream;
use crate::state::DialogId;

static NEXT_IMPORT_ID: AtomicU64 = AtomicU64::new(1);

/// One import identity for a document prepared off the UI thread.
pub(super) fn next_import_id() -> u64 {
    NEXT_IMPORT_ID.fetch_add(1, Ordering::Relaxed)
}

/// Whether a new dialog replaces a bridge-consent prompt.
#[cfg(feature = "agent-bridge")]
pub(super) fn bridge_consent_is_displaced(current: Option<&DialogId>) -> bool {
    current == Some(&DialogId::AgentConsent)
}

impl App {
    #[cfg(feature = "agent-bridge")]
    pub(super) fn record_displaced_consent(&mut self, cx: &Context<Self>) {
        if bridge_consent_is_displaced(self.state.read(cx).active_dialog.as_ref()) {
            self.pending_bridge_consent = true;
        }
    }

    /// Commit a live text draft before an action reads the document; false aborts it.
    pub(crate) fn commit_text_before_io(&mut self, action: &str, cx: &mut Context<Self>) -> bool {
        if self.state.read(cx).text_edit.is_none() {
            return true;
        }
        match self.commit_text_edit(cx) {
            Ok(()) => true,
            Err(error) => {
                self.show_action_error(format!("{action} failed: {error}"), cx);
                false
            }
        }
    }

    fn save_document(&mut self, doc_id: &str) -> Result<(), ServiceError> {
        let file_io = self
            .file_io
            .clone()
            .ok_or_else(|| ServiceError::Conflict("no file boundary is open".into()))?;
        let path = self
            .sessions
            .get(doc_id)
            .and_then(|session| session.source_path())
            .map(Path::to_path_buf)
            .ok_or_else(|| ServiceError::Conflict("the document has no save path".into()))?;
        self.sessions
            .save(doc_id, file_io.as_ref(), &path, &SaveStream)
            .map(|_| ())
    }

    /// The first open tab with unsaved changes, in tab order.
    fn first_dirty_tab(&self) -> Option<String> {
        self.document_tabs
            .iter()
            .find(|doc_id| {
                self.sessions
                    .get(doc_id)
                    .is_some_and(|session| session.is_dirty())
            })
            .cloned()
    }

    /// Called by the platform close request. `false` keeps the window open.
    pub(crate) fn should_close_window(&mut self, cx: &mut Context<Self>) -> bool {
        if self.document_job.is_some()
            || matches!(
                self.state.read(cx).print.job_status,
                crate::state::PrintJobStatus::Preparing
            )
        {
            self.show_toast(
                "Wait for the running operation to finish".to_string(),
                crate::state::ToastSeverity::Warn,
                cx,
            );
            return false;
        }
        // The text draft is UI state, so the dirty check cannot see it: commit first.
        if self.state.read(cx).text_edit.is_some()
            && let Err(error) = self.commit_text_edit(cx)
        {
            self.show_action_error(format!("Text: {error}"), cx);
            return false;
        }
        let Some(doc_id) = self.first_dirty_tab() else {
            return true;
        };
        if self
            .active_document
            .as_ref()
            .is_none_or(|document| document.doc_id != doc_id)
            && let Err(error) = self.activate_document(&doc_id, cx)
        {
            self.show_action_error(format!("Window: {error}"), cx);
            return false;
        }
        self.pending_close = Some(super::CloseIntent::Window { doc_id });
        #[cfg(feature = "agent-bridge")]
        self.record_displaced_consent(cx);
        self.state.update(cx, |state, _| {
            state.open_dialog(DialogId::DirtyClose);
        });
        cx.notify();
        false
    }

    pub(crate) fn close_window_from_title_bar(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.should_close_window(cx) {
            window.remove_window();
        }
    }

    /// File > New: open the New Document dialog and close any open menu first.
    pub(crate) fn new_document_action(&mut self, _: &NewDocumentAction, cx: &mut Context<Self>) {
        if self.document_tabs.len() >= super::cross_doc::MAX_DOCUMENTS {
            self.show_toast(
                format!(
                    "Workspace full: close a document first (max {})",
                    super::cross_doc::MAX_DOCUMENTS
                ),
                crate::state::ToastSeverity::Error,
                cx,
            );
            return;
        }
        self.open_new_document(cx);
    }

    /// View > Toggle Side Panels: flips `dock_open`; the menu label follows it.
    pub(crate) fn toggle_side_panels_action(
        &mut self,
        _: &ToggleSidePanelsAction,
        cx: &mut Context<Self>,
    ) {
        self.state
            .update(cx, |state, _| state.dock_open = !state.dock_open);
        cx.notify();
    }

    /// Tab-bar dock toggle: flip the right dock between side-by-side and stacked;
    /// the View menu's toggle stays on Hide/Show.
    pub(crate) fn toggle_dock_layout(&mut self, cx: &mut Context<Self>) {
        self.state.update(cx, |state, _| {
            state.right_dock_layout = match state.right_dock_layout {
                crate::state::RightDockLayout::SideBySide => crate::state::RightDockLayout::Stacked,
                crate::state::RightDockLayout::Stacked => crate::state::RightDockLayout::SideBySide,
            };
        });
        cx.notify();
    }

    /// Status-bar History trigger: show the History panel and open the dock,
    /// since a closed dock would hide the panel.
    pub(crate) fn show_history_panel(&mut self, cx: &mut Context<Self>) {
        self.state.update(cx, |state, _| {
            state.layer_tab = crate::state::LayerTab::History;
            state.dock_open = true;
        });
        cx.notify();
    }

    pub(crate) fn close_document_action(&mut self, _: &CloseDocument, cx: &mut Context<Self>) {
        // The startup Recovery prompt owns the window until the user chooses.
        if self.state.read(cx).active_dialog == Some(DialogId::Recovery) {
            return;
        }
        if !self.commit_text_before_io("Close", cx) {
            return;
        }
        self.pending_close = None;
        let Some(doc_id) = self
            .active_document
            .as_ref()
            .map(|document| document.doc_id.clone())
        else {
            return;
        };
        let dirty = self
            .sessions
            .get(&doc_id)
            .is_some_and(|session| session.is_dirty());
        if dirty {
            self.pending_close = Some(super::CloseIntent::Document { doc_id });
            #[cfg(feature = "agent-bridge")]
            self.record_displaced_consent(cx);
            self.state.update(cx, |state, _| {
                state.open_dialog(DialogId::DirtyClose);
            });
            cx.notify();
            return;
        }
        // A clean close also replaces the consent prompt. Record it before
        // the document state clears the dialog.
        #[cfg(feature = "agent-bridge")]
        self.record_displaced_consent(cx);
        self.close_active_document(cx);
    }

    fn close_active_document(&mut self, cx: &mut Context<Self>) {
        let Some(doc_id) = self
            .active_document
            .as_ref()
            .map(|document| document.doc_id.clone())
        else {
            return;
        };
        self.close_document_by_id(&doc_id, cx);
    }

    fn close_document_by_id(&mut self, doc_id: &str, cx: &mut Context<Self>) {
        // The tab path owns next-tab activation and last-tab cleanup.
        self.close_document_tab_unchecked(doc_id, cx);
        self.state.update(cx, |state, _| {
            state.active_dialog = None;
            state.status_error = None;
        });
        self.maybe_show_pending_bridge_consent(cx);
        cx.notify();
    }

    /// Cancel the dirty-close prompt; the document/tab stays open and dirty.
    pub(crate) fn dirty_close_cancel(&mut self, cx: &mut Context<Self>) {
        self.pending_close = None;
        self.state.update(cx, |state, _| {
            state.active_dialog = None;
            state.clear_dialog_transient_selectors();
        });
        // A consent prompt DirtyClose replaced goes back up on Cancel. A
        // confirmed quit never reaches this path, so consent stays retired.
        self.maybe_show_pending_bridge_consent(cx);
        cx.notify();
    }

    pub(crate) fn dirty_close_discard(&mut self, cx: &mut Context<Self>) {
        self.finish_pending_close(cx);
    }

    fn finish_pending_close(&mut self, cx: &mut Context<Self>) {
        let intent = self.pending_close.take().or_else(|| {
            self.active_document
                .as_ref()
                .map(|document| super::CloseIntent::Document {
                    doc_id: document.doc_id.clone(),
                })
        });
        if let Some(intent) = intent {
            self.finish_close_intent(intent, cx);
        }
    }

    fn finish_close_intent(&mut self, intent: super::CloseIntent, cx: &mut Context<Self>) {
        self.state.update(cx, |state, _| {
            state.active_dialog = None;
            state.clear_dialog_transient_selectors();
        });
        match intent {
            super::CloseIntent::Document { doc_id } => {
                self.close_document_by_id(&doc_id, cx);
                self.maybe_show_pending_bridge_consent(cx);
            }
            super::CloseIntent::Tab { doc_id } => {
                self.close_document_tab_unchecked(&doc_id, cx);
            }
            super::CloseIntent::Window { doc_id } => {
                self.close_document_by_id(&doc_id, cx);
                // Prompt the next dirty tab; only a resolved window is armed.
                if self.should_close_window(cx) {
                    #[cfg(feature = "agent-bridge")]
                    {
                        self.pending_bridge_consent = false;
                        // A confirmed quit retires the prompt the close re-showed.
                        self.state.update(cx, |state, _| state.active_dialog = None);
                    }
                    self.pending_window_close = true;
                }
            }
        }
    }

    fn save_in_flight(&self, cx: &Context<Self>) -> bool {
        matches!(
            self.state.read(cx).save_progress.phase,
            crate::state::SaveProgressPhase::Encoding | crate::state::SaveProgressPhase::Writing
        )
    }

    /// Save then close. A failure keeps the document open and dirty.
    pub(crate) fn dirty_close_save(&mut self, cx: &mut Context<Self>) {
        if self.save_in_flight(cx) {
            return;
        }
        self.state.update(cx, |state, _| {
            state.active_dialog = None;
            state.clear_dialog_transient_selectors();
        });
        let Some(doc_id) = self
            .pending_close
            .as_ref()
            .map(|intent| intent.doc_id().to_owned())
            .or_else(|| {
                self.active_document
                    .as_ref()
                    .map(|document| document.doc_id.clone())
            })
        else {
            self.pending_close = None;
            self.maybe_show_pending_bridge_consent(cx);
            self.set_status_error(Some("Save failed: no document to close".into()), cx);
            return;
        };
        if self.pending_close.is_none() {
            self.pending_close = Some(super::CloseIntent::Document {
                doc_id: doc_id.clone(),
            });
        }
        let source_path = self
            .sessions
            .get(&doc_id)
            .and_then(|session| session.source_path())
            .map(Path::to_path_buf);
        let layer_count = self
            .sessions
            .get(&doc_id)
            .map(|session| session.loaded_document().content_snapshot().layers.len())
            .unwrap_or(0);
        let Some(source_path) = source_path else {
            if self
                .active_document
                .as_ref()
                .is_none_or(|document| document.doc_id != doc_id)
                && let Err(error) = self.activate_document(&doc_id, cx)
            {
                self.pending_close = None;
                self.maybe_show_pending_bridge_consent(cx);
                self.set_status_error(Some(format!("Save As failed: {error}")), cx);
                return;
            }
            self.prompt_save_as(cx);
            return;
        };
        let format = save_format_for_source(&source_path);
        if matches!(format, Some(SaveTargetFormat::Flat(_))) && layer_count > 1 {
            if self
                .active_document
                .as_ref()
                .is_none_or(|document| document.doc_id != doc_id)
                && let Err(error) = self.activate_document(&doc_id, cx)
            {
                self.pending_close = None;
                self.maybe_show_pending_bridge_consent(cx);
                self.set_status_error(Some(format!("Save As failed: {error}")), cx);
                return;
            }
            self.prompt_save_as(cx);
            return;
        }
        match format {
            Some(SaveTargetFormat::Ptz) => match self.save_document(&doc_id) {
                Ok(()) => self.finish_pending_close(cx),
                Err(error) => {
                    self.pending_close = None;
                    self.maybe_show_pending_bridge_consent(cx);
                    let status = format!("Save failed ({}): {error}", error.code());
                    self.set_status_error(Some(status), cx);
                }
            },
            Some(SaveTargetFormat::Flat(flat_format)) => {
                let close_intent = self.pending_close.clone();
                self.save_flat_direct(&doc_id, source_path, flat_format, false, close_intent, cx);
            }
            None => {
                self.prompt_save_as(cx);
            }
        }
    }

    fn save_quality_key(format: crate::state::ExportFormat) -> &'static str {
        match format {
            crate::state::ExportFormat::Jpeg => "photrez.save_quality.jpeg",
            crate::state::ExportFormat::WebP => "photrez.save_quality.webp",
            crate::state::ExportFormat::Png => "photrez.save_quality.png",
        }
    }

    fn saved_quality_for(&self, format: crate::state::ExportFormat) -> Option<u8> {
        use crate::services::settings::SettingsStore as _;
        let settings = self.settings.as_ref()?;
        let raw = settings.read(Self::save_quality_key(format))?;
        raw.trim()
            .parse::<u8>()
            .ok()
            .map(|value| value.clamp(1, 100))
    }

    fn persist_saved_quality(&self, format: crate::state::ExportFormat, quality: u8) {
        use crate::services::settings::SettingsStore as _;
        if let Some(settings) = &self.settings {
            settings.write(
                Self::save_quality_key(format),
                &quality.clamp(1, 100).to_string(),
            );
        }
    }

    fn begin_save_progress(
        &mut self,
        phase: crate::state::SaveProgressPhase,
        label: String,
        cancel: Option<crate::state::CancelSlot>,
        cx: &mut Context<Self>,
    ) -> u64 {
        let generation = self.state.update(cx, |state, _| {
            state.save_generation = state.save_generation.wrapping_add(1);
            state.save_progress = crate::state::SaveProgressState {
                phase,
                label,
                cancellable: cancel.is_some(),
            };
            state.save_cancel = cancel;
            state.save_generation
        });
        cx.notify();
        generation
    }

    fn finish_save_progress(
        &mut self,
        generation: u64,
        phase: crate::state::SaveProgressPhase,
        label: String,
        cx: &mut Context<Self>,
    ) {
        let updated = self.state.update(cx, |state, _| {
            if state.save_generation != generation {
                return false;
            }
            state.save_progress = crate::state::SaveProgressState {
                phase,
                label,
                cancellable: false,
            };
            state.save_cancel = None;
            true
        });
        if !updated {
            return;
        }
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(2500))
                .await;
            let _ = this.update(cx, |app, cx| {
                app.state.update(cx, |state, _| {
                    if state.save_generation == generation {
                        state.save_progress = crate::state::SaveProgressState::default();
                    }
                });
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn cancel_active_save(&mut self, cx: &mut Context<Self>) {
        self.state.update(cx, |state, _| {
            if let Some(cancel) = state.save_cancel.as_ref() {
                cancel.cancel();
            }
        });
        cx.notify();
    }

    pub(crate) fn save_document_action(&mut self, _: &SaveDocument, cx: &mut Context<Self>) {
        if self.save_in_flight(cx) {
            return;
        }
        if !self.commit_text_before_io("Save", cx) {
            return;
        }
        self.cancel_in_flight_autosave(cx);
        let Some(doc_id) = self
            .active_document
            .as_ref()
            .map(|document| document.doc_id.clone())
        else {
            self.set_status_error(Some("Save failed: no active document".into()), cx);
            return;
        };
        let (source_path, layer_count) = match self.sessions.get(&doc_id) {
            Some(session) => (
                session.source_path().map(Path::to_path_buf),
                session.loaded_document().content_snapshot().layers.len(),
            ),
            None => {
                self.set_status_error(Some("Save failed: no active document".into()), cx);
                return;
            }
        };
        let Some(source_path) = source_path else {
            self.prompt_save_as(cx);
            return;
        };
        match save_format_for_source(&source_path) {
            Some(SaveTargetFormat::Ptz) => {
                self.start_async_ptz_save(&doc_id, source_path, false, None, cx);
            }
            Some(SaveTargetFormat::Flat(_)) if layer_count > 1 => {
                self.prompt_save_as(cx);
            }
            Some(SaveTargetFormat::Flat(flat_format)) => {
                self.save_flat_direct(&doc_id, source_path, flat_format, false, None, cx);
            }
            None => {
                self.prompt_save_as(cx);
            }
        }
    }

    fn save_flat_direct(
        &mut self,
        doc_id: &str,
        path: PathBuf,
        format: crate::state::ExportFormat,
        adopt_as_save_as: bool,
        close_intent: Option<super::CloseIntent>,
        cx: &mut Context<Self>,
    ) {
        if format == crate::state::ExportFormat::Jpeg {
            if !adopt_as_save_as && let Some(quality) = self.saved_quality_for(format) {
                self.start_async_flat_save(
                    doc_id,
                    path,
                    format,
                    quality,
                    adopt_as_save_as,
                    close_intent,
                    cx,
                );
                return;
            }
            let default_quality = self.saved_quality_for(format).unwrap_or(92);
            self.state.update(cx, |state, _| {
                state.save_quality = Some(crate::state::SaveQualityState {
                    doc_id: doc_id.to_owned(),
                    path,
                    format,
                    quality: default_quality,
                    adopt_as_save_as,
                });
                state.open_dialog(DialogId::SaveQuality);
            });
            cx.notify();
            return;
        }
        self.start_async_flat_save(
            doc_id,
            path,
            format,
            100,
            adopt_as_save_as,
            close_intent,
            cx,
        );
    }

    pub(crate) fn save_document_as_action(&mut self, _: &SaveDocumentAs, cx: &mut Context<Self>) {
        if self.save_in_flight(cx) {
            return;
        }
        if !self.commit_text_before_io("Save As", cx) {
            return;
        }
        self.cancel_in_flight_autosave(cx);
        self.prompt_save_as(cx);
    }

    fn prompt_save_as(&mut self, cx: &mut Context<Self>) {
        let Some(doc_id) = self
            .active_document
            .as_ref()
            .map(|document| document.doc_id.clone())
        else {
            self.pending_close = None;
            self.maybe_show_pending_bridge_consent(cx);
            self.set_status_error(Some("Save As failed: no active document".into()), cx);
            return;
        };
        let Some((directory, suggested)) = self.save_as_prompt() else {
            self.pending_close = None;
            self.maybe_show_pending_bridge_consent(cx);
            self.set_status_error(Some("Save As failed: no active document".into()), cx);
            return;
        };
        let close_intent = self
            .pending_close
            .clone()
            .filter(|intent| intent.doc_id() == doc_id);
        let receiver = cx.prompt_for_new_path(&directory, Some(&suggested));
        cx.spawn(async move |this, cx| {
            let (selected, status) = match receiver.await {
                Ok(Ok(Some(path))) => (Some(path), None),
                Ok(Ok(None)) => (None, None),
                Ok(Err(error)) => (None, Some(format!("Save As failed: {error:?}"))),
                Err(error) => (None, Some(format!("Save As dialog failed: {error:?}"))),
            };
            let Some(selected) = selected else {
                this.update(cx, |app, cx| {
                    app.clear_close_intent(close_intent.as_ref(), cx);
                    if let Some(status) = status {
                        app.set_status_error(Some(status), cx);
                    }
                })
                .ok();
                return;
            };
            let result = this.update(cx, |app, cx| {
                app.save_document_to(&doc_id, &selected, close_intent.as_ref(), cx)
            });
            if let Ok(Err(error)) = result {
                this.update(cx, |app, cx| app.set_status_error(Some(error), cx))
                    .ok();
            }
        })
        .detach();
    }

    fn save_as_prompt(&self) -> Option<(PathBuf, String)> {
        self.active_document.as_ref()?;
        Some((
            self.suggested_directory(),
            format!("{}.ptz", self.suggested_stem()),
        ))
    }

    fn clear_close_intent(&mut self, intent: Option<&super::CloseIntent>, cx: &mut Context<Self>) {
        if intent.is_some_and(|intent| self.pending_close.as_ref() == Some(intent)) {
            self.pending_close = None;
            self.maybe_show_pending_bridge_consent(cx);
        }
    }

    fn save_document_to(
        &mut self,
        doc_id: &str,
        path: &Path,
        close_intent: Option<&super::CloseIntent>,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let (path, format) = match resolve_save_path(path) {
            Ok(resolved) => resolved,
            Err(error) => {
                self.clear_close_intent(close_intent, cx);
                return Err(error);
            }
        };
        match format {
            SaveTargetFormat::Ptz => {
                self.start_async_ptz_save(doc_id, path, true, close_intent.cloned(), cx);
                Ok(())
            }
            SaveTargetFormat::Flat(flat_format) => {
                let layer_count = self
                    .sessions
                    .get(doc_id)
                    .map(|session| session.loaded_document().content_snapshot().layers.len())
                    .unwrap_or(0);
                if layer_count > 1 {
                    self.state.update(cx, |state, _| {
                        state.save_flatten = Some(crate::state::SaveFlattenConfirmState {
                            doc_id: doc_id.to_owned(),
                            path,
                            format: flat_format,
                            layer_count,
                            save_ptz_backup: true,
                        });
                        state.open_dialog(DialogId::SaveFlattenConfirm);
                    });
                    cx.notify();
                    return Ok(());
                }
                self.save_flat_direct(doc_id, path, flat_format, true, close_intent.cloned(), cx);
                Ok(())
            }
        }
    }

    pub(crate) fn toggle_save_flatten_backup(&mut self, cx: &mut Context<Self>) {
        self.state.update(cx, |state, _| {
            if let Some(flatten) = state.save_flatten.as_mut() {
                flatten.save_ptz_backup = !flatten.save_ptz_backup;
            }
        });
        cx.notify();
    }

    pub(crate) fn cancel_save_flatten(&mut self, cx: &mut Context<Self>) {
        let close_intent = self.pending_close.clone();
        self.state.update(cx, |state, _| {
            state.save_flatten = None;
            state.active_dialog = None;
            state.clear_dialog_transient_selectors();
        });
        self.clear_close_intent(close_intent.as_ref(), cx);
        cx.notify();
    }

    pub(crate) fn confirm_save_flatten(&mut self, cx: &mut Context<Self>) {
        let Some(flatten) = self.state.update(cx, |state, _| {
            state.active_dialog = None;
            state.clear_dialog_transient_selectors();
            state.save_flatten.take()
        }) else {
            return;
        };
        let close_intent = self
            .pending_close
            .clone()
            .filter(|intent| intent.doc_id() == flatten.doc_id);
        if flatten.save_ptz_backup {
            let backup_path = flatten.path.with_extension("ptz");
            let backup_result = (|| -> Result<(), String> {
                let file_io = self.ensure_file_io()?;
                file_io
                    .approve_path(&backup_path)
                    .map_err(|error| format!("Backup save failed ({}): {error}", error.code()))?;
                let snapshot = self
                    .sessions
                    .get(&flatten.doc_id)
                    .ok_or_else(|| "Backup save failed: document session is not open".to_owned())?
                    .loaded_document()
                    .save_snapshot()
                    .map_err(|error| format!("Backup save failed ({}): {error}", error.code()))?;
                snapshot
                    .write_to(
                        file_io.as_ref(),
                        &backup_path,
                        &SaveStream,
                        crate::services::save_stream::PublishMode::Replace,
                    )
                    .map_err(|error| format!("Backup save failed ({}): {error}", error.code()))?;
                Ok(())
            })();
            if let Err(error) = backup_result {
                self.clear_close_intent(close_intent.as_ref(), cx);
                self.set_status_error(Some(error), cx);
                return;
            }
            self.record_recent_file(&backup_path, cx);
        }
        self.save_flat_direct(
            &flatten.doc_id,
            flatten.path,
            flatten.format,
            true,
            close_intent,
            cx,
        );
    }

    pub(crate) fn set_save_quality(&mut self, quality: u8, cx: &mut Context<Self>) {
        self.state.update(cx, |state, _| {
            if let Some(save_quality) = state.save_quality.as_mut() {
                save_quality.quality = quality.clamp(1, 100);
            }
        });
        cx.notify();
    }

    pub(crate) fn cancel_save_quality(&mut self, cx: &mut Context<Self>) {
        let close_intent = self.pending_close.clone();
        self.state.update(cx, |state, _| {
            state.save_quality = None;
            state.active_dialog = None;
            state.clear_dialog_transient_selectors();
        });
        self.clear_close_intent(close_intent.as_ref(), cx);
        cx.notify();
    }

    pub(crate) fn confirm_save_quality(&mut self, cx: &mut Context<Self>) {
        let Some(quality_state) = self.state.update(cx, |state, _| {
            state.active_dialog = None;
            state.clear_dialog_transient_selectors();
            state.save_quality.take()
        }) else {
            return;
        };
        self.persist_saved_quality(quality_state.format, quality_state.quality);
        let close_intent = self
            .pending_close
            .clone()
            .filter(|intent| intent.doc_id() == quality_state.doc_id);
        self.start_async_flat_save(
            &quality_state.doc_id,
            quality_state.path,
            quality_state.format,
            quality_state.quality,
            quality_state.adopt_as_save_as,
            close_intent,
            cx,
        );
    }

    fn start_async_ptz_save(
        &mut self,
        doc_id: &str,
        path: PathBuf,
        adopt_as_save_as: bool,
        close_intent: Option<super::CloseIntent>,
        cx: &mut Context<Self>,
    ) {
        let prefix = if adopt_as_save_as { "Save As" } else { "Save" };
        let setup = (|| -> Result<_, String> {
            let file_io = self.ensure_file_io()?;
            file_io
                .approve_path(&path)
                .map_err(|error| format!("{prefix} failed ({}): {error}", error.code()))?;
            let session = self
                .sessions
                .get(doc_id)
                .ok_or_else(|| format!("{prefix} failed: document session is not open"))?;
            let revision = session.revision();
            let snapshot = session
                .loaded_document()
                .save_snapshot()
                .map_err(|error| format!("{prefix} failed ({}): {error}", error.code()))?;
            Ok((file_io, revision, snapshot))
        })();
        let (file_io, saved_revision, snapshot) = match setup {
            Ok(values) => values,
            Err(error) => {
                self.clear_close_intent(close_intent.as_ref(), cx);
                self.set_status_error(Some(error), cx);
                return;
            }
        };
        let cancel_slot = crate::state::CancelSlot::new();
        let cancel_flag = cancel_slot.flag();
        let encoded_layers = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let total_layers = snapshot.raster_count();
        let generation = self.begin_save_progress(
            crate::state::SaveProgressPhase::Encoding,
            "Saving project...".to_string(),
            Some(cancel_slot),
            cx,
        );
        let doc_id = doc_id.to_owned();
        let progress_counter = Arc::clone(&encoded_layers);
        cx.spawn(async move |this, cx| {
            let write_path = path.clone();
            let outcome = cx
                .background_spawn(async move {
                    let mut on_progress = |done: usize, _total: usize| {
                        progress_counter.store(done, Ordering::Relaxed);
                    };
                    snapshot.write_to_with_hooks(
                        file_io.as_ref(),
                        &write_path,
                        &SaveStream,
                        crate::services::save_stream::PublishMode::Replace,
                        Some(cancel_flag.as_ref()),
                        Some(&mut on_progress),
                    )
                })
                .await;
            let _ = this.update(cx, |app, cx| match outcome {
                Ok(authorized_path) => {
                    let display_name = adopt_as_save_as
                        .then(|| {
                            authorized_path
                                .file_name()
                                .and_then(OsStr::to_str)
                                .filter(|name| !name.is_empty())
                                .map(str::to_owned)
                        })
                        .flatten();
                    let _ = app.sessions.adopt_saved_file(
                        &doc_id,
                        &authorized_path,
                        saved_revision,
                        display_name.clone(),
                    );
                    if let Some(name) = display_name
                        && app
                            .active_document
                            .as_ref()
                            .is_some_and(|doc| doc.doc_id == doc_id)
                    {
                        app.state.update(cx, |state, _| state.document_name = name);
                    }
                    app.state.update(cx, |state, _| state.status_error = None);
                    app.record_recent_file(&authorized_path, cx);
                    app.project_tabs(cx);
                    app.finish_save_progress(
                        generation,
                        crate::state::SaveProgressPhase::Done,
                        "Saved".to_string(),
                        cx,
                    );
                    if let Some(ref intent) = close_intent
                        && app.pending_close.as_ref() == Some(intent)
                    {
                        app.pending_close = None;
                        app.finish_close_intent(intent.clone(), cx);
                    } else if close_intent.is_some() {
                        app.maybe_show_pending_bridge_consent(cx);
                    }
                }
                Err(ServiceError::Cancelled(_)) => {
                    app.clear_close_intent(close_intent.as_ref(), cx);
                    app.finish_save_progress(
                        generation,
                        crate::state::SaveProgressPhase::Cancelled,
                        "Cancelled".to_string(),
                        cx,
                    );
                }
                Err(ServiceError::Published(message)) => {
                    let _ = app.sessions.mark_unconfirmed_save(&doc_id, Some(&path));
                    app.clear_close_intent(close_intent.as_ref(), cx);
                    app.finish_save_progress(
                        generation,
                        crate::state::SaveProgressPhase::Error,
                        "Save failed".to_string(),
                        cx,
                    );
                    app.set_status_error(
                        Some(format!("{prefix} failed (E_PUBLISHED): {message}")),
                        cx,
                    );
                }
                Err(ServiceError::PublishedUnconfirmed(message)) => {
                    let _ = app.sessions.mark_unconfirmed_save(&doc_id, None);
                    app.clear_close_intent(close_intent.as_ref(), cx);
                    app.finish_save_progress(
                        generation,
                        crate::state::SaveProgressPhase::Error,
                        "Save failed".to_string(),
                        cx,
                    );
                    app.set_status_error(
                        Some(format!(
                            "{prefix} failed (E_PUBLISHED_UNCONFIRMED): {message}"
                        )),
                        cx,
                    );
                }
                Err(error) => {
                    app.clear_close_intent(close_intent.as_ref(), cx);
                    app.finish_save_progress(
                        generation,
                        crate::state::SaveProgressPhase::Error,
                        "Save failed".to_string(),
                        cx,
                    );
                    app.set_status_error(
                        Some(format!("{prefix} failed ({}): {error}", error.code())),
                        cx,
                    );
                }
            });
        })
        .detach();
        if total_layers > 0 {
            cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(50))
                        .await;
                    let stop = this
                        .update(cx, |app, cx| {
                            let state = app.state.read(cx);
                            if state.save_generation != generation
                                || !matches!(
                                    state.save_progress.phase,
                                    crate::state::SaveProgressPhase::Encoding
                                        | crate::state::SaveProgressPhase::Writing
                                )
                            {
                                return true;
                            }
                            let done = encoded_layers.load(Ordering::Relaxed);
                            let (phase, label) = if done >= total_layers {
                                (
                                    crate::state::SaveProgressPhase::Writing,
                                    "Writing to disk...".to_string(),
                                )
                            } else if done > 0 {
                                (
                                    crate::state::SaveProgressPhase::Encoding,
                                    format!("Encoding {done}/{total_layers} layers"),
                                )
                            } else {
                                return false;
                            };
                            app.state.update(cx, |state, _| {
                                state.save_progress.phase = phase;
                                state.save_progress.label = label;
                            });
                            cx.notify();
                            false
                        })
                        .unwrap_or(true);
                    if stop {
                        break;
                    }
                }
            })
            .detach();
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn start_async_flat_save(
        &mut self,
        doc_id: &str,
        path: PathBuf,
        format: crate::state::ExportFormat,
        quality: u8,
        adopt_as_save_as: bool,
        close_intent: Option<super::CloseIntent>,
        cx: &mut Context<Self>,
    ) {
        let setup = (|| -> Result<_, String> {
            let (content, input, image_format) = self.prepare_export_snapshot(doc_id, &path)?;
            let revision = self
                .sessions
                .get(doc_id)
                .ok_or_else(|| "Save failed: document session is not open".to_owned())?
                .revision();
            Ok((content, input, image_format, revision))
        })();
        let (content, input, image_format, saved_revision) = match setup {
            Ok(values) => values,
            Err(error) => {
                self.clear_close_intent(close_intent.as_ref(), cx);
                self.set_status_error(Some(error), cx);
                return;
            }
        };
        let generation = self.begin_save_progress(
            crate::state::SaveProgressPhase::Encoding,
            format!("Saving {}...", format.label()),
            None,
            cx,
        );
        let doc_id = doc_id.to_owned();
        cx.spawn(async move |this, cx| {
            let write_path = path.clone();
            let outcome = cx
                .background_spawn(async move {
                    Self::run_export_job(content, input, image_format, quality, &write_path)
                })
                .await;
            let _ = this.update(cx, |app, cx| match outcome {
                Ok(()) => {
                    let display_name = adopt_as_save_as
                        .then(|| {
                            path.file_name()
                                .and_then(OsStr::to_str)
                                .filter(|name| !name.is_empty())
                                .map(str::to_owned)
                        })
                        .flatten();
                    let _ = app.sessions.adopt_saved_file(
                        &doc_id,
                        &path,
                        saved_revision,
                        display_name.clone(),
                    );
                    if let Some(name) = display_name
                        && app
                            .active_document
                            .as_ref()
                            .is_some_and(|doc| doc.doc_id == doc_id)
                    {
                        app.state.update(cx, |state, _| state.document_name = name);
                    }
                    app.state.update(cx, |state, _| state.status_error = None);
                    app.record_recent_file(&path, cx);
                    app.project_tabs(cx);
                    app.finish_save_progress(
                        generation,
                        crate::state::SaveProgressPhase::Done,
                        "Saved".to_string(),
                        cx,
                    );
                    if let Some(ref intent) = close_intent
                        && app.pending_close.as_ref() == Some(intent)
                    {
                        app.pending_close = None;
                        app.finish_close_intent(intent.clone(), cx);
                    } else if close_intent.is_some() {
                        app.maybe_show_pending_bridge_consent(cx);
                    }
                }
                Err(error) => {
                    app.clear_close_intent(close_intent.as_ref(), cx);
                    app.finish_save_progress(
                        generation,
                        crate::state::SaveProgressPhase::Error,
                        "Save failed".to_string(),
                        cx,
                    );
                    app.set_status_error(Some(error), cx);
                }
            });
        })
        .detach();
    }

    pub(crate) fn open_document_action(&mut self, _: &OpenDocument, cx: &mut Context<Self>) {
        if self.state.read(cx).loading.is_some() {
            self.set_status_error(Some("Open: a document is already loading".into()), cx);
            return;
        }
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Open".into()),
        });
        cx.spawn(async move |this, cx| {
            let paths = match receiver.await {
                Ok(Ok(Some(paths))) => paths,
                Ok(Ok(None)) => return,
                Ok(Err(error)) => {
                    let status = format!("Open failed: {error:?}");
                    this.update(cx, |app, cx| app.set_status_error(Some(status), cx))
                        .ok();
                    return;
                }
                Err(error) => {
                    let status = format!("Open dialog failed: {error:?}");
                    this.update(cx, |app, cx| app.set_status_error(Some(status), cx))
                        .ok();
                    return;
                }
            };
            if paths.is_empty() {
                return;
            }
            this.update(cx, |app, cx| app.open_paths_async(paths, cx))
                .ok();
        })
        .detach();
    }

    /// Open one project or import one raster synchronously; the OS file-drop
    /// path uses this, the picker path keeps its async decode.
    pub(crate) fn open_path_file(
        &mut self,
        path: &Path,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if self.state.read(cx).loading.is_some() {
            return Err("Open: a document is already loading".to_owned());
        }
        if path
            .extension()
            .and_then(OsStr::to_str)
            .is_some_and(|extension| extension.eq_ignore_ascii_case("ptz"))
        {
            let file_io = self.ensure_file_io()?;
            return self.open_startup_document(path, file_io.as_ref(), cx);
        }
        let file_io = self.ensure_file_io()?;
        let decoded = image_files::decode_import(file_io.as_ref(), path)
            .map_err(|error| format!("Open failed ({}): {error}", error.code()))?;
        self.install_import(decoded, path, cx)
    }

    pub(crate) fn install_import(
        &mut self,
        decoded: image_files::DecodedImport,
        path: &Path,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let loaded = super::open::prepare_import(decoded, path)?;
        self.install_prepared_import(loaded, super::open::saveable_import_source(path), cx)?;
        if super::recents::is_recent_image_path(path) {
            self.record_recent_file(path, cx);
        }
        Ok(())
    }

    /// Install a document an off-thread import already prepared and warmed.
    pub(crate) fn install_prepared_import(
        &mut self,
        mut loaded: LoadedDocument,
        source_path: Option<PathBuf>,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let rgba = std::mem::take(&mut loaded.display_rgba);
        let canvas = CanvasImage::from_rgba(loaded.display_width, loaded.display_height, rgba)
            .map_err(|error| format!("image presentation failed: {error:?}"))?;
        self.install_document(loaded, canvas, source_path, cx)
    }

    pub(crate) fn export_document_action(&mut self, _: &ExportDocument, cx: &mut Context<Self>) {
        self.open_export_dialog(None, cx);
    }

    /// Open the Export dialog, optionally presetting a format.
    pub(crate) fn open_export_dialog(
        &mut self,
        format: Option<crate::state::ExportFormat>,
        cx: &mut Context<Self>,
    ) {
        // The startup Recovery prompt owns the window until the user chooses.
        if self.state.read(cx).active_dialog == Some(DialogId::Recovery) {
            return;
        }
        if !self.commit_text_before_io("Export", cx) {
            return;
        }
        if self.active_document.is_none() {
            self.set_status_error(Some("Export failed: no active document".into()), cx);
            return;
        }
        #[cfg(feature = "agent-bridge")]
        self.record_displaced_consent(cx);
        self.state.update(cx, |state, _| {
            if let Some(format) = format {
                state.export_format = format;
            }
            state.export_in_progress = false;
            state.export_done_name = None;
            state.export_error = None;
            state.open_dialog(DialogId::Export);
        });
        cx.notify();
    }

    /// Quick Export: open the save picker directly and toast on completion.
    pub(crate) fn quick_export(
        &mut self,
        format: crate::state::ExportFormat,
        cx: &mut Context<Self>,
    ) {
        if self.state.read(cx).active_dialog == Some(DialogId::Recovery) {
            return;
        }
        if !self.commit_text_before_io("Export", cx) {
            return;
        }
        let Some(doc_id) = self
            .active_document
            .as_ref()
            .map(|document| document.doc_id.clone())
        else {
            self.set_status_error(Some("Export failed: no active document".into()), cx);
            return;
        };
        let directory = self.suggested_directory();
        let suggested = format!("{}.{}", self.suggested_stem(), format.extension());
        let quality = self.state.read(cx).export_quality;
        let receiver = cx.prompt_for_new_path(&directory, Some(&suggested));
        cx.spawn(async move |this, cx| {
            let selected = match receiver.await {
                Ok(Ok(Some(path))) => match Self::checked_export_path(&path, format) {
                    Ok(path) => path,
                    Err(error) => {
                        this.update(cx, |app, cx| app.set_status_error(Some(error), cx))
                            .ok();
                        return;
                    }
                },
                Ok(Ok(None)) => return,
                Ok(Err(error)) => {
                    let status = format!("Export failed: {error:?}");
                    this.update(cx, |app, cx| app.set_status_error(Some(status), cx))
                        .ok();
                    return;
                }
                Err(error) => {
                    let status = format!("Export dialog failed: {error:?}");
                    this.update(cx, |app, cx| app.set_status_error(Some(status), cx))
                        .ok();
                    return;
                }
            };
            let snapshot =
                this.update(cx, |app, _| app.prepare_export_snapshot(&doc_id, &selected));
            let (content, input, image_format) = match snapshot {
                Ok(Ok(snapshot)) => snapshot,
                Ok(Err(error)) => {
                    this.update(cx, |app, cx| app.set_status_error(Some(error), cx))
                        .ok();
                    return;
                }
                Err(_) => return,
            };
            let outcome = cx
                .background_spawn(async move {
                    Self::run_export_job(content, input, image_format, quality, &selected)
                        .map(|()| selected)
                })
                .await;
            let _ = this.update(cx, |app, cx| match outcome {
                Ok(path) => {
                    app.set_status_error(None, cx);
                    let name = path.file_name().and_then(OsStr::to_str).unwrap_or("image");
                    app.show_toast(
                        crate::i18n::t_args("dialogs.export.saved", &[("name", name)]),
                        crate::state::ToastSeverity::Info,
                        cx,
                    );
                }
                Err(error) => app.set_status_error(Some(error), cx),
            });
        })
        .detach();
    }

    /// Complete the suffix, refusing a name the dialog did not confirm.
    fn checked_export_path(
        path: &Path,
        format: crate::state::ExportFormat,
    ) -> Result<std::path::PathBuf, String> {
        let mut completed = path.to_path_buf();
        if completed.extension().is_none() {
            completed.set_extension(format.extension());
        }
        if completed != path && completed.exists() {
            return Err(format!(
                "Export failed: {} already exists; pick another name",
                completed.display()
            ));
        }
        Ok(completed)
    }

    /// The dialog's Export button: pick a path and encode with the chosen format and quality.
    pub(crate) fn export_now(&mut self, cx: &mut Context<Self>) {
        if self.state.read(cx).export_in_progress {
            return;
        }
        let Some((directory, suggested)) = self.export_prompt(cx) else {
            self.set_status_error(Some("Export failed: no active document".into()), cx);
            return;
        };
        let Some(doc_id) = self
            .active_document
            .as_ref()
            .map(|document| document.doc_id.clone())
        else {
            self.set_status_error(Some("Export failed: no active document".into()), cx);
            return;
        };
        let quality = self.state.read(cx).export_quality;
        let format = self.state.read(cx).export_format;
        self.state.update(cx, |state, _| {
            state.clear_dialog_transient_selectors();
            state.export_in_progress = true;
            state.export_done_name = None;
            state.export_error = None;
        });
        cx.notify();
        let receiver = cx.prompt_for_new_path(&directory, Some(&suggested));
        cx.spawn(async move |this, cx| {
            let selected = match receiver.await {
                Ok(Ok(Some(path))) => match Self::checked_export_path(&path, format) {
                    Ok(path) => path,
                    Err(error) => {
                        this.update(cx, |app, cx| {
                            app.state.update(cx, |state, _| {
                                state.export_in_progress = false;
                                state.export_error = Some(error.clone());
                            });
                            app.set_status_error(Some(error), cx);
                        })
                        .ok();
                        return;
                    }
                },
                Ok(Ok(None)) => {
                    this.update(cx, |app, cx| {
                        app.state
                            .update(cx, |state, _| state.export_in_progress = false);
                        cx.notify();
                    })
                    .ok();
                    return;
                }
                Ok(Err(error)) => {
                    let status = format!("Export failed: {error:?}");
                    this.update(cx, |app, cx| {
                        app.state.update(cx, |state, _| {
                            state.export_in_progress = false;
                            state.export_error = Some(status.clone());
                        });
                        app.set_status_error(Some(status), cx);
                    })
                    .ok();
                    return;
                }
                Err(error) => {
                    let status = format!("Export dialog failed: {error:?}");
                    this.update(cx, |app, cx| {
                        app.state.update(cx, |state, _| {
                            state.export_in_progress = false;
                            state.export_error = Some(status.clone());
                        });
                        app.set_status_error(Some(status), cx);
                    })
                    .ok();
                    return;
                }
            };
            let snapshot =
                this.update(cx, |app, _| app.prepare_export_snapshot(&doc_id, &selected));
            let (content, input, format) = match snapshot {
                Ok(Ok(snapshot)) => snapshot,
                Ok(Err(error)) => {
                    this.update(cx, |app, cx| {
                        app.state.update(cx, |state, _| {
                            state.export_in_progress = false;
                            state.export_error = Some(error.clone());
                        });
                        app.set_status_error(Some(error), cx);
                    })
                    .ok();
                    return;
                }
                Err(_) => return,
            };
            let outcome = cx
                .background_spawn(async move {
                    Self::run_export_job(content, input, format, quality, &selected)
                        .map(|()| selected)
                })
                .await;
            let _ = this.update(cx, |app, cx| match outcome {
                Ok(path) => {
                    let name = path
                        .file_name()
                        .and_then(OsStr::to_str)
                        .unwrap_or("image")
                        .to_owned();
                    app.state.update(cx, |state, _| {
                        state.export_in_progress = false;
                        state.export_done_name = Some(name.clone());
                        state.export_error = None;
                    });
                    app.set_status_error(None, cx);
                    app.show_toast(
                        crate::i18n::t_args("dialogs.export.saved", &[("name", name.as_str())]),
                        crate::state::ToastSeverity::Info,
                        cx,
                    );
                }
                Err(error) => {
                    app.state.update(cx, |state, _| {
                        state.export_in_progress = false;
                        state.export_error = Some(error.clone());
                    });
                    app.set_status_error(Some(error), cx);
                }
            });
        })
        .detach();
    }

    fn export_prompt(&self, cx: &Context<Self>) -> Option<(PathBuf, String)> {
        self.active_document.as_ref()?;
        let extension = self.state.read(cx).export_format.extension();
        Some((
            self.suggested_directory(),
            format!("{}.{extension}", self.suggested_stem()),
        ))
    }

    fn suggested_directory(&self) -> PathBuf {
        self.active_document
            .as_ref()
            .and_then(|document| self.sessions.get(&document.doc_id))
            .and_then(|session| session.source_path())
            .and_then(Path::parent)
            .map(Path::to_path_buf)
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_else(|| PathBuf::from("."))
    }

    fn suggested_stem(&self) -> String {
        self.active_document
            .as_ref()
            .and_then(|document| self.sessions.get(&document.doc_id))
            .map(|session| {
                Path::new(session.display_name())
                    .file_stem()
                    .and_then(OsStr::to_str)
                    .filter(|stem| !stem.is_empty())
                    .unwrap_or("Untitled")
                    .to_owned()
            })
            .unwrap_or_else(|| "Untitled".to_owned())
    }

    /// Capture an O(1) owned compositor snapshot for off-thread export.
    fn prepare_export_snapshot(
        &self,
        doc_id: &str,
        path: &Path,
    ) -> Result<
        (
            photrez_core::document::content::PtzDocumentContent,
            super::canvas_refresh::ProjectionInput,
            ImageFormat,
        ),
        String,
    > {
        let format = ImageFormat::from_export_path(path)
            .map_err(|error| format!("Export failed ({}): {error}", error.code()))?;
        let session = self
            .sessions
            .get(doc_id)
            .ok_or_else(|| "Export failed: the document session is not open".to_owned())?;
        let loaded = session.loaded_document();
        let content = loaded.content_snapshot().to_ptz_content();
        let ids: Vec<String> = content
            .layers
            .iter()
            .filter(|layer| layer.layer_type == LayerType::Raster)
            .map(|layer| layer.id.clone())
            .collect();
        let input = Self::owned_composite_input(&loaded.document, &ids);
        Ok((content, input, format))
    }

    /// Composite, encode, and write an export off the UI thread.
    fn run_export_job(
        content: photrez_core::document::content::PtzDocumentContent,
        input: super::canvas_refresh::ProjectionInput,
        format: ImageFormat,
        quality: u8,
        path: &Path,
    ) -> Result<(), String> {
        let composite = photrez_core::render::compositor::composite_layers_with_font_data(
            &content,
            &input,
            Some(crate::INTER),
        )
        .map_err(|error| format!("Export failed: document render failed: {error}"))?;
        let bytes = image_files::encode_export(
            composite.width,
            composite.height,
            &composite.pixels,
            format,
            quality,
        )
        .map_err(|error| format!("Export failed ({}): {error}", error.code()))?;
        image_files::write_export(path, &bytes).map_err(|error| match error {
            // The file is already published; only its directory entry is not
            // durable. Saying "Export failed" would deny bytes that are on disk.
            ServiceError::Published(message) => format!(
                "Export written to {} but its directory sync failed, so durability is not confirmed: {message}",
                path.display()
            ),
            ServiceError::PublishedUnconfirmed(message) => format!(
                "Export written, but {} may no longer name it after the destination moved: {message}",
                path.display()
            ),
            other => format!("Export failed ({}): {other}", other.code()),
        })
    }

    /// Capture an O(1) owned compositor snapshot for off-thread print or preview.
    fn prepare_print_snapshot(
        &self,
        doc_id: &str,
    ) -> Result<
        (
            photrez_core::document::content::PtzDocumentContent,
            super::canvas_refresh::ProjectionInput,
            String,
        ),
        PrintError,
    > {
        let session = self.sessions.get(doc_id).ok_or_else(|| {
            PrintError::Service(ServiceError::Conflict(
                "document session is not open".into(),
            ))
        })?;
        let loaded = session.loaded_document();
        let content = loaded.content_snapshot().to_ptz_content();
        let ids: Vec<String> = content
            .layers
            .iter()
            .filter(|layer| layer.layer_type == LayerType::Raster)
            .map(|layer| layer.id.clone())
            .collect();
        let input = Self::owned_composite_input(&loaded.document, &ids);
        Ok((content, input, session.display_name().to_owned()))
    }

    fn refresh_print_preview(&mut self, cx: &mut Context<Self>) {
        crate::views::dialogs::print::set_preview_image(None);
        let Some(doc_id) = self
            .active_document
            .as_ref()
            .map(|document| document.doc_id.clone())
        else {
            return;
        };
        let Ok((content, input, _name)) = self.prepare_print_snapshot(&doc_id) else {
            return;
        };
        let generation = self.state.update(cx, |state, _| {
            state.print.preview_generation = state.print.preview_generation.wrapping_add(1);
            state.print.preview_loading = true;
            state.print.preview_generation
        });
        cx.spawn(async move |this, cx| {
            let rendered = cx
                .background_spawn(async move {
                    let composite =
                        photrez_core::render::compositor::composite_layers_with_font_data(
                            &content,
                            &input,
                            Some(crate::INTER),
                        )
                        .ok()?;
                    crate::display::canvas_bridge::render_image_from_rgba(
                        composite.width,
                        composite.height,
                        &composite.pixels,
                    )
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                let is_current = {
                    let state = app.state.read(cx);
                    state.active_dialog == Some(DialogId::Print)
                        && state.print.preview_generation == generation
                };
                if is_current {
                    crate::views::dialogs::print::set_preview_image(rendered);
                    app.state.update(cx, |state, _| {
                        state.print.preview_loading = false;
                    });
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(crate) fn open_printer_properties(&mut self, cx: &mut Context<Self>) {
        let printer = {
            let print = &self.state.read(cx).print;
            print.printers.get(print.printer).cloned()
        };
        let Some(printer) = printer else {
            self.show_toast(
                "No printer selected".to_string(),
                crate::state::ToastSeverity::Info,
                cx,
            );
            return;
        };
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    crate::services::print::PrintService::default()
                        .open_printer_properties(&printer)
                })
                .await;
            if let Err(error) = result {
                let message = match error {
                    PrintError::UnsupportedPlatform => {
                        "Printer properties are managed by the system".to_string()
                    }
                    other => format!("Printer properties: {other}"),
                };
                let _ = this.update(cx, |app, cx| {
                    app.show_toast(message, crate::state::ToastSeverity::Info, cx);
                });
            }
        })
        .detach();
    }

    pub(crate) fn print_document_action(&mut self, _: &PrintDocument, cx: &mut Context<Self>) {
        // The startup Recovery prompt owns the window until the user chooses.
        if self.state.read(cx).active_dialog == Some(DialogId::Recovery) {
            return;
        }
        if !self.commit_text_before_io("Print", cx) {
            return;
        }
        if self.active_document.is_none() {
            self.set_status_error(
                Some("Print failed (E_CONFLICT): no active document".into()),
                cx,
            );
            return;
        }
        let printers = crate::services::print::PrintService::default().list_printers();
        self.open_print_dialog_with_printers(printers, cx);
    }

    pub(crate) fn open_print_dialog_with_printers(
        &mut self,
        printers: Result<Vec<String>, PrintError>,
        cx: &mut Context<Self>,
    ) {
        #[cfg(feature = "agent-bridge")]
        self.record_displaced_consent(cx);
        crate::views::dialogs::print::clear_preview_drag();
        let (printers, print_error) = printer_list_result(printers);
        self.state.update(cx, |state, _| {
            state.clear_dialog_transient_selectors();
            state.print.printers = printers;
            state.print.error = print_error;
            state.print.printer = 0;
            state.print.job_generation = state.print.job_generation.wrapping_add(1);
            state.print.job_status = crate::state::PrintJobStatus::Idle;
            state.open_dialog(DialogId::Print);
        });
        self.refresh_print_papers(cx);
        self.refresh_print_preview(cx);
    }

    /// Re-list the platform printers for the Print dialog's refresh control.
    pub(crate) fn refresh_printers(&mut self, cx: &mut Context<Self>) {
        let result = crate::services::print::PrintService::default().list_printers();
        let (printers, print_error) = printer_list_result(result);
        self.state.update(cx, |state, _| {
            state.print.printers = printers;
            state.print.error = print_error;
            state.print.printer = 0;
        });
        self.refresh_print_papers(cx);
    }

    /// Ask the selected printer's driver for its paper sizes and store them for
    /// the Paper Size row. Only Windows can answer; elsewhere the sizes stay
    /// unknown without a failure, so the row says it has no list.
    pub(crate) fn refresh_print_papers(&mut self, cx: &mut Context<Self>) {
        #[cfg(windows)]
        let (papers, reason) = {
            let printer = self
                .state
                .read(cx)
                .print
                .printers
                .get(self.state.read(cx).print.printer)
                .cloned();
            match printer {
                Some(printer) => {
                    match crate::services::print::PrintService::default().paper_sizes(&printer) {
                        Ok(sizes) => (Some(sizes), None),
                        Err(error) => (None, Some(error.to_string())),
                    }
                }
                None => (None, None),
            }
        };
        #[cfg(not(windows))]
        let (papers, reason) = (None, None);
        if self
            .state
            .read(cx)
            .num_field
            .as_ref()
            .is_some_and(|field| field.id.starts_with("print-"))
        {
            self.commit_num_field(cx);
        }
        self.state.update(cx, |state, _| {
            apply_print_papers(&mut state.print, papers, reason);
        });
        cx.notify();
    }

    /// The Print dialog's Print button: composite and spool asynchronously.
    pub(crate) fn print_now(&mut self, cx: &mut Context<Self>) {
        if matches!(
            self.state.read(cx).print.job_status,
            crate::state::PrintJobStatus::Preparing | crate::state::PrintJobStatus::Sent
        ) {
            return;
        }
        self.commit_num_field(cx);
        let Some(doc_id) = self
            .active_document
            .as_ref()
            .map(|document| document.doc_id.clone())
        else {
            let msg = "Print failed (E_CONFLICT): no active document".to_string();
            self.state.update(cx, |state, _| {
                state.print.job_status = crate::state::PrintJobStatus::Error(msg.clone());
            });
            self.set_status_error(Some(msg), cx);
            return;
        };
        let (content, input, document_name) = match self.prepare_print_snapshot(&doc_id) {
            Ok(snapshot) => snapshot,
            Err(error) => {
                let msg = format!("Print failed ({}): {error}", error.code());
                self.state.update(cx, |state, _| {
                    state.print.job_status = crate::state::PrintJobStatus::Error(msg.clone());
                });
                self.set_status_error(Some(msg), cx);
                return;
            }
        };
        let settings = {
            let state = self.state.read(cx);
            let paper = selected_print_paper(&state.print);
            let mut settings = PrintSettings::default();
            settings.set_copies(state.print.copies.clamp(1, 999));
            settings.set_orientation(if state.print.landscape {
                crate::services::print::Orientation::Landscape
            } else {
                crate::services::print::Orientation::Portrait
            });
            settings.set_paper(paper.index, paper.width_mm, paper.height_mm);
            settings.set_selected_printer(state.print.printers.get(state.print.printer).cloned());
            settings.set_layout(
                state.print.margins_mm,
                state.print.center_on_page,
                state.print.scale_to_fit,
                state.print.scale_percent,
            );
            settings.set_offsets(state.print.left_offset_mm, state.print.top_offset_mm);
            settings
        };
        let backend = Arc::clone(&self.print_backend);
        let job_generation = self.state.update(cx, |state, _| {
            state.clear_dialog_transient_selectors();
            state.print.job_generation = state.print.job_generation.wrapping_add(1);
            state.print.job_status = crate::state::PrintJobStatus::Preparing;
            state.print.job_generation
        });
        cx.notify();
        cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_spawn(async move {
                    let rendered =
                        photrez_core::render::compositor::composite_layers_with_font_data(
                            &content,
                            &input,
                            Some(crate::INTER),
                        )
                        .map_err(|error| {
                            PrintError::Service(ServiceError::Validation(format!(
                                "document render failed: {error}"
                            )))
                        })?;
                    let request = PrintRequest {
                        pixels: &rendered.pixels,
                        width: rendered.width,
                        height: rendered.height,
                        settings: &settings,
                        document_name: &document_name,
                        output_path: None,
                    };
                    backend.print(&request, &PrintCancellation::default())
                })
                .await;
            let sent = this
                .update(cx, |app, cx| match outcome {
                    Ok(()) => {
                        app.state.update(cx, |state, _| {
                            if state.print.job_generation == job_generation {
                                state.print.job_status = crate::state::PrintJobStatus::Sent;
                            }
                        });
                        app.set_status_error(None, cx);
                        cx.notify();
                        true
                    }
                    Err(error) => {
                        let msg = format!("Print failed ({}): {error}", error.code());
                        app.state.update(cx, |state, _| {
                            if state.print.job_generation == job_generation {
                                state.print.job_status =
                                    crate::state::PrintJobStatus::Error(msg.clone());
                            }
                        });
                        app.set_status_error(Some(msg), cx);
                        cx.notify();
                        false
                    }
                })
                .unwrap_or(false);
            if sent {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(800))
                    .await;
                let _ = this.update(cx, |app, cx| {
                    let should_close = {
                        let state = app.state.read(cx);
                        state.active_dialog == Some(DialogId::Print)
                            && state.print.job_generation == job_generation
                            && matches!(state.print.job_status, crate::state::PrintJobStatus::Sent)
                    };
                    if should_close {
                        crate::views::dialogs::print::clear_preview_drag();
                        crate::views::dialogs::print::set_preview_image(None);
                        app.state.update(cx, |state, _| {
                            state.print.preview_generation =
                                state.print.preview_generation.wrapping_add(1);
                            state.print.job_status = crate::state::PrintJobStatus::Idle;
                            state.active_dialog = None;
                            state.clear_dialog_transient_selectors();
                        });
                        app.maybe_show_pending_bridge_consent(cx);
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    #[cfg(test)]
    pub(crate) fn export_to_path_for_test(
        &mut self,
        path: &Path,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let doc_id = self.active_doc_id()?;
        let (content, input, format) = self.prepare_export_snapshot(&doc_id, path)?;
        let quality = self.state.read(cx).export_quality;
        Self::run_export_job(content, input, format, quality, path)?;
        self.set_status_error(None, cx);
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn save_to_path_for_test(
        &mut self,
        path: &Path,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let doc_id = self.active_doc_id()?;
        let file_io = self.ensure_file_io()?;
        file_io
            .approve_path(path)
            .map_err(|error| format!("Save As failed ({}): {error}", error.code()))?;
        self.sessions
            .save(&doc_id, file_io.as_ref(), path, &SaveStream)
            .map_err(|error| format!("Save As failed ({}): {error}", error.code()))?;
        self.state.update(cx, |state, _| state.status_error = None);
        self.project_tabs(cx);
        cx.notify();
        Ok(())
    }

    #[cfg(feature = "agent-bridge")]
    /// Put the startup Recovery dialog back over a consent prompt the bridge
    /// installed. The prompt waits for the dialog-close path.
    pub(crate) fn defer_bridge_consent(&mut self, cx: &mut Context<Self>) {
        if self.state.read(cx).active_dialog != Some(DialogId::AgentConsent) {
            return;
        }
        self.state.update(cx, |state, cx| {
            state.open_dialog(DialogId::Recovery);
            cx.notify();
        });
        self.pending_bridge_consent = true;
    }

    #[cfg(not(feature = "agent-bridge"))]
    pub(crate) fn maybe_show_pending_bridge_consent(&mut self, _cx: &mut Context<Self>) {}

    #[cfg(feature = "agent-bridge")]
    /// Show a deferred bridge consent prompt once no dialog covers the shell.
    pub(crate) fn maybe_show_pending_bridge_consent(&mut self, cx: &mut Context<Self>) {
        if self.bridge_consent() != crate::agent_bridge::BridgeConsent::None {
            // A granted bridge must never reopen as a modal prompt; the
            // non-modal Revoke bar already covers the granted state.
            self.pending_bridge_consent = false;
            return;
        }
        if !self.pending_bridge_consent || self.state.read(cx).active_dialog.is_some() {
            return;
        }
        self.pending_bridge_consent = false;
        self.state.update(cx, |state, cx| {
            state.open_dialog(DialogId::AgentConsent);
            cx.notify();
        });
    }

    /// Whole-canvas rotate/flip: one core step, then drop derived views and refit.
    pub(crate) fn transform_canvas(
        &mut self,
        op: photrez_core::protocol::CanvasTransform,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if !self.commit_text_before_io("Transform Canvas", cx) {
            return Ok(());
        }
        self.state
            .update(cx, |state, _| crate::app::crop::reset_active_crop(state));
        let doc_id = self.active_doc_id()?;
        self.cancel_zoom_animation();
        self.cancel_transform_drag(cx);
        self.clear_brush_anchor();
        let label = match op {
            photrez_core::protocol::CanvasTransform::FlipHorizontal
            | photrez_core::protocol::CanvasTransform::FlipVertical => "Flip Canvas",
            _ => "Rotate Canvas",
        };
        // A large Background remaps off the UI thread; the metadata command and
        // history entry still run here once the bits are ready.
        if let Some((layer_id, layer_epoch, before, version)) =
            self.canvas_transform_snapshot(&doc_id)
            && u64::from(before.grid.width()) * u64::from(before.grid.height())
                >= super::heavy_ops::HEAVY_PIXELS
        {
            let generation = self.begin_heavy_op(label, cx);
            cx.spawn(async move |this, cx| {
                let after = cx
                    .background_spawn(async move {
                        photrez_core::pixel::Document::remap_canvas_state(&before, op)
                    })
                    .await;
                let _ = this.update(cx, |app, cx| {
                    if !app.take_heavy_op(generation, cx) {
                        return;
                    }
                    if app
                        .active_document
                        .as_ref()
                        .map(|active| active.doc_id.as_str())
                        != Some(doc_id.as_str())
                    {
                        return;
                    }
                    let current = app
                        .sessions
                        .get(&doc_id)
                        .map(|session| session.loaded_document().document.history_version());
                    if current != Some(version) {
                        return;
                    }
                    if let Some(after) = after
                        && let Some(session) = app.sessions.get_mut(&doc_id)
                    {
                        session
                            .loaded_document_mut()
                            .document
                            .install_canvas_transform(&layer_id, layer_epoch, after);
                    }
                    let result = app.apply_core_command(
                        &doc_id,
                        photrez_core::protocol::Command::TransformCanvas { op },
                        true,
                        cx,
                    );
                    if let Err(error) = app.finish_canvas_transform(&doc_id, result, cx) {
                        app.show_action_error(format!("Canvas: {error}"), cx);
                    }
                });
            })
            .detach();
            return Ok(());
        }
        let result = self.apply_core_command(
            &doc_id,
            photrez_core::protocol::Command::TransformCanvas { op },
            true,
            cx,
        );
        self.finish_canvas_transform(&doc_id, result, cx)
    }

    /// The identity Background a canvas transform bakes, with its version.
    fn canvas_transform_snapshot(
        &self,
        doc_id: &str,
    ) -> Option<(
        String,
        u64,
        Arc<photrez_core::raster::state_node::StateNode>,
        u64,
    )> {
        let loaded = self.sessions.get(doc_id)?.loaded_document();
        let content = loaded.content_snapshot();
        let background = content.layers.iter().rev().find(|layer| {
            layer.is_background == Some(true)
                && layer.layer_type == LayerType::Raster
                && layer.width == content.width
                && layer.height == content.height
                && crate::app::transform_geometry::is_identity_transform(&layer.transform)
        })?;
        let canonical = loaded.document.get_layer(&background.id)?;
        Some((
            background.id.clone(),
            canonical.epoch(),
            canonical.current_state(),
            loaded.document.history_version(),
        ))
    }

    /// Drop derived views after a canvas transform and refit the camera.
    fn finish_canvas_transform(
        &mut self,
        doc_id: &str,
        result: Result<(), String>,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if result.is_ok() {
            self.viewport_cache.evict_document(doc_id);
            self.gpu_viewport.evict_document(doc_id);
            self.refresh_layer_thumbs(doc_id);
            self.refresh_smart_text_size(cx);
            if let Some(document) = self.active_document.as_mut() {
                document.camera = None;
            }
        }
        cx.notify();
        result
    }

    /// Clear the active dialog ID; each caller owns any session cleanup.
    pub(crate) fn close_active_dialog(&mut self, cx: &mut Context<Self>) {
        if self.state.read(cx).active_dialog == Some(DialogId::Export)
            && self.state.read(cx).export_in_progress
        {
            return;
        }
        if self.state.read(cx).active_dialog == Some(DialogId::Print)
            && matches!(
                self.state.read(cx).print.job_status,
                crate::state::PrintJobStatus::Preparing
            )
        {
            return;
        }
        if self.state.read(cx).active_dialog == Some(DialogId::Print) {
            crate::views::dialogs::print::clear_preview_drag();
            crate::views::dialogs::print::set_preview_image(None);
        }
        self.commit_num_field(cx);
        self.state.update(cx, |state, _| {
            if state.active_dialog == Some(DialogId::Recovery) {
                state.recovery_entries.clear();
            }
            if state.active_dialog == Some(DialogId::Print) {
                state.print.preview_generation = state.print.preview_generation.wrapping_add(1);
                state.print.job_generation = state.print.job_generation.wrapping_add(1);
                state.print.preview_loading = false;
            }
            state.export_done_name = None;
            state.export_error = None;
            state.save_flatten = None;
            state.paint_adjustment_prompt = None;
            state.save_quality = None;
            state.print.job_status = crate::state::PrintJobStatus::Idle;
            state.active_dialog = None;
            state.clear_dialog_transient_selectors();
        });
        self.maybe_show_pending_bridge_consent(cx);
        cx.notify();
    }

    /// Escape on a dialog without a field-specific handler; the chrome routes it
    /// here. Alert prompts (dirty close) keep their explicit decision buttons.
    pub(crate) fn dismiss_chrome_dialog(&mut self, cx: &mut Context<Self>) {
        let dialog = self.state.read(cx).active_dialog;
        if dialog == Some(DialogId::Export) && self.state.read(cx).export_in_progress {
            return;
        }
        if dialog == Some(DialogId::Print)
            && matches!(
                self.state.read(cx).print.job_status,
                crate::state::PrintJobStatus::Preparing
            )
        {
            return;
        }
        if dialog == Some(DialogId::SaveFlattenConfirm) {
            self.cancel_save_flatten(cx);
            return;
        }
        if dialog == Some(DialogId::SaveQuality) {
            self.cancel_save_quality(cx);
            return;
        }
        let dropdown_open = {
            let state = self.state.read(cx);
            state.export_format_open
                || state.print.paper_open
                || state.print.unit_open
                || state.print.printer_open
        };
        if dropdown_open && matches!(dialog, Some(DialogId::Export | DialogId::Print)) {
            self.state
                .update(cx, |state, _| state.clear_dialog_transient_selectors());
            cx.notify();
            return;
        }
        match dialog {
            Some(DialogId::Settings) => self.close_settings(cx),
            Some(DialogId::About)
            | Some(DialogId::Export)
            | Some(DialogId::PaintAdjustmentPrompt)
            | Some(DialogId::RasterizeLayerPrompt)
            | Some(DialogId::Print)
            | Some(DialogId::Recovery) => self.close_active_dialog(cx),
            // Escape on the consent prompt is a denial, like its Deny button.
            #[cfg(feature = "agent-bridge")]
            Some(DialogId::AgentConsent) => self.deny_bridge(cx),
            _ => {}
        }
    }

    pub(crate) fn set_status_error(&mut self, error: Option<String>, cx: &mut Context<Self>) {
        if self.state.read(cx).status_error.as_ref() == error.as_ref() {
            return;
        }
        self.state.update(cx, |state, _| state.status_error = error);
        cx.notify();
    }
}

fn printer_list_result(result: Result<Vec<String>, PrintError>) -> (Vec<String>, Option<String>) {
    match result {
        Ok(printers) => (printers, None),
        Err(error) => (Vec::new(), Some(error.to_string())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::tests::open_test_window;

    #[test]
    fn an_extensionless_export_path_takes_the_chosen_format() {
        use crate::state::ExportFormat;
        use std::path::{Path, PathBuf};
        assert_eq!(
            App::checked_export_path(Path::new("shot"), ExportFormat::WebP),
            Ok(PathBuf::from("shot.webp"))
        );
        assert_eq!(
            App::checked_export_path(Path::new("shot.png"), ExportFormat::Jpeg),
            Ok(PathBuf::from("shot.png"))
        );
    }

    #[test]
    fn a_completed_export_name_never_replaces_an_unconfirmed_file() {
        use crate::state::ExportFormat;
        let directory = std::env::temp_dir().join(format!("photrez-export-{}", std::process::id()));
        std::fs::create_dir_all(&directory).expect("temp dir");
        let taken = directory.join("shot.png");
        std::fs::write(&taken, b"keep").expect("seed file");
        let refused = App::checked_export_path(&directory.join("shot"), ExportFormat::Png);
        assert!(refused.is_err(), "the unconfirmed name is refused");
        assert_eq!(std::fs::read(&taken).expect("seed survives"), b"keep");
        let confirmed = App::checked_export_path(&taken, ExportFormat::Png);
        assert_eq!(
            confirmed,
            Ok(taken.clone()),
            "the dialog-confirmed path still writes"
        );
        std::fs::remove_dir_all(&directory).ok();
    }
    #[cfg(feature = "agent-bridge")]
    use crate::app::tests::{TestDirectory, mount_fixture_app};

    fn mount_commands_test_app(
        cx: &mut gpui_kit::TestAppContext,
    ) -> (
        gpui_kit::WindowHandle<gpui_kit::base::Root>,
        gpui_kit::Entity<App>,
    ) {
        open_test_window(cx, 1366.0, |window, cx| App::new(window, None, None, cx))
    }

    /// A dirty close records the consent prompt it displaces, and Cancel
    /// brings it back with the document still open and dirty.
    #[cfg(feature = "agent-bridge")]
    #[gpui_kit::test]
    fn dirty_close_cancel_restores_a_displaced_consent_prompt(cx: &mut gpui_kit::TestAppContext) {
        let (window, content) = mount_commands_test_app(cx);
        cx.update_window(window.into(), |_, _, cx| {
            content.update(cx, |app, cx| {
                let doc_id = dirty_document_with_consent(app, cx);
                assert!(
                    app.sessions
                        .get(&doc_id)
                        .expect("the test session is registered")
                        .is_dirty(),
                    "the test document must take the dirty-close branch"
                );

                app.close_document_action(&CloseDocument, cx);

                assert_eq!(app.state.read(cx).active_dialog, Some(DialogId::DirtyClose));
                assert!(
                    app.pending_bridge_consent,
                    "the dirty branch must record the displaced consent prompt"
                );

                app.dirty_close_cancel(cx);

                assert_eq!(
                    app.state.read(cx).active_dialog,
                    Some(DialogId::AgentConsent),
                    "Cancel must restore the displaced consent prompt"
                );
                assert!(
                    app.active_document.is_some(),
                    "Cancel keeps the document open"
                );
                assert!(
                    app.sessions
                        .get(&doc_id)
                        .expect("the test session is registered")
                        .is_dirty(),
                    "Cancel leaves the document dirty"
                );
            });
        })
        .expect("test window remains open");
    }

    /// Install the test document, mark it dirty and put the consent prompt up.
    #[cfg(feature = "agent-bridge")]
    fn dirty_document_with_consent(app: &mut App, cx: &mut gpui_kit::Context<App>) -> String {
        app.install_test_document(cx);
        let doc_id = app
            .active_document
            .as_ref()
            .expect("the test document is installed")
            .doc_id
            .clone();
        app.sessions
            .mark_dirty(&doc_id)
            .expect("mark the test document dirty");
        app.state.update(cx, |state, cx| {
            state.open_dialog(DialogId::AgentConsent);
            cx.notify();
        });
        doc_id
    }

    /// Discarding a dirty close restores the consent prompt it displaced.
    #[cfg(feature = "agent-bridge")]
    #[gpui_kit::test]
    fn dirty_close_discard_restores_a_displaced_consent_prompt(cx: &mut gpui_kit::TestAppContext) {
        let (window, content) = mount_commands_test_app(cx);
        cx.update_window(window.into(), |_, _, cx| {
            content.update(cx, |app, cx| {
                dirty_document_with_consent(app, cx);
                app.close_document_action(&CloseDocument, cx);
                assert_eq!(app.state.read(cx).active_dialog, Some(DialogId::DirtyClose));

                app.dirty_close_discard(cx);

                assert!(app.active_document.is_none(), "discard closes the document");
                assert_eq!(
                    app.state.read(cx).active_dialog,
                    Some(DialogId::AgentConsent),
                    "discard restores the displaced consent prompt"
                );
            });
        })
        .expect("test window remains open");
    }

    /// A successful dirty save closes the document and restores the consent
    /// prompt it displaced.
    #[cfg(feature = "agent-bridge")]
    #[gpui_kit::test]
    fn dirty_close_save_closes_and_restores_a_displaced_consent_prompt(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        let directory = TestDirectory::new();
        let (window, content, _source) = mount_fixture_app(cx, &directory);
        cx.update_window(window.into(), |_, _, cx| {
            content.update(cx, |app, cx| {
                app.mark_active_document_dirty_for_test()
                    .expect("the fixture session accepts an edit");
                app.state.update(cx, |state, cx| {
                    state.open_dialog(DialogId::AgentConsent);
                    cx.notify();
                });
                app.close_document_action(&CloseDocument, cx);
                assert_eq!(app.state.read(cx).active_dialog, Some(DialogId::DirtyClose));

                app.dirty_close_save(cx);

                assert!(
                    app.active_document.is_none(),
                    "a saved close closes the document"
                );
                assert_eq!(
                    app.state.read(cx).active_dialog,
                    Some(DialogId::AgentConsent),
                    "save restores the displaced consent prompt"
                );
                assert!(
                    app.state.read(cx).status_error.is_none(),
                    "the save succeeds"
                );
            });
        })
        .expect("test window remains open");
    }

    /// A failed dirty save restores the consent prompt and keeps the document
    /// open.
    #[cfg(feature = "agent-bridge")]
    #[gpui_kit::test]
    fn dirty_close_save_failure_restores_a_displaced_consent_prompt(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        let directory = TestDirectory::new();
        let (window, content, _source) = mount_fixture_app(cx, &directory);
        std::fs::remove_dir_all(directory.path()).expect("the scratch root is removable");
        cx.update_window(window.into(), |_, _, cx| {
            content.update(cx, |app, cx| {
                app.mark_active_document_dirty_for_test()
                    .expect("the fixture session accepts an edit");
                app.state.update(cx, |state, cx| {
                    state.open_dialog(DialogId::AgentConsent);
                    cx.notify();
                });
                app.close_document_action(&CloseDocument, cx);
                assert_eq!(app.state.read(cx).active_dialog, Some(DialogId::DirtyClose));

                app.dirty_close_save(cx);

                assert!(
                    app.active_document.is_some(),
                    "a failed save keeps the document open"
                );
                assert_eq!(
                    app.state.read(cx).active_dialog,
                    Some(DialogId::AgentConsent),
                    "the failed save restores the displaced consent prompt"
                );
                assert!(
                    app.state
                        .read(cx)
                        .status_error
                        .as_deref()
                        .is_some_and(|error| error.starts_with("Save failed")),
                    "the failure is reported"
                );
            });
        })
        .expect("test window remains open");
    }

    /// Cancelling the Save As prompt a dirty close opens restores the consent
    /// prompt and keeps the document open.
    #[cfg(feature = "agent-bridge")]
    #[gpui_kit::test]
    fn dirty_close_save_as_cancel_restores_a_displaced_consent_prompt(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        let (window, content) = mount_commands_test_app(cx);
        cx.update_window(window.into(), |_, _, cx| {
            content.update(cx, |app, cx| {
                dirty_document_with_consent(app, cx);
                app.close_document_action(&CloseDocument, cx);
                assert_eq!(app.state.read(cx).active_dialog, Some(DialogId::DirtyClose));
                app.dirty_close_save(cx);
            });
        })
        .expect("test window remains open");
        assert!(
            cx.did_prompt_for_new_path(),
            "a source-less document asks for a path"
        );
        cx.simulate_new_path_selection(|_| None);
        cx.run_until_parked();
        cx.update_window(window.into(), |_, _, cx| {
            content.update(cx, |app, cx| {
                assert!(
                    app.active_document.is_some(),
                    "a cancelled Save As keeps the document open"
                );
                assert_eq!(
                    app.state.read(cx).active_dialog,
                    Some(DialogId::AgentConsent),
                    "cancelling Save As restores the displaced consent prompt"
                );
            });
        })
        .expect("test window remains open");
    }

    /// A confirmed window quit retires the displaced consent prompt instead of
    /// restoring it.
    #[cfg(feature = "agent-bridge")]
    #[gpui_kit::test]
    fn window_quit_retires_a_displaced_consent_prompt(cx: &mut gpui_kit::TestAppContext) {
        let (window, content) = mount_commands_test_app(cx);
        cx.update_window(window.into(), |_, _, cx| {
            content.update(cx, |app, cx| {
                dirty_document_with_consent(app, cx);
                assert!(
                    !app.should_close_window(cx),
                    "a dirty document asks before closing"
                );
                assert_eq!(app.state.read(cx).active_dialog, Some(DialogId::DirtyClose));
                assert!(
                    app.pending_bridge_consent,
                    "the close records the displaced consent prompt"
                );

                app.dirty_close_discard(cx);

                assert!(
                    !app.pending_bridge_consent,
                    "a confirmed quit retires the prompt"
                );
                assert!(app.pending_window_close, "the window close is armed");
                assert_eq!(app.state.read(cx).active_dialog, None);
            });
        })
        .expect("test window remains open");
    }

    /// A window close chains every dirty tab before it is armed.
    #[gpui_kit::test]
    fn window_close_chains_every_dirty_tab(cx: &mut gpui_kit::TestAppContext) {
        let (window, content) = mount_commands_test_app(cx);
        cx.update_window(window.into(), |_, _, cx| {
            content.update(cx, |app, cx| {
                app.install_test_document(cx);
                let clean = app
                    .active_document
                    .as_ref()
                    .expect("the test document is installed")
                    .doc_id
                    .clone();
                app.create_document(8, 8, cx).expect("second tab");
                let second = app
                    .active_document
                    .as_ref()
                    .expect("second tab is active")
                    .doc_id
                    .clone();
                app.sessions
                    .mark_dirty(&second)
                    .expect("the second tab is dirty");
                app.create_document(8, 8, cx).expect("third tab");
                let third = app
                    .active_document
                    .as_ref()
                    .expect("third tab is active")
                    .doc_id
                    .clone();
                app.sessions
                    .mark_dirty(&third)
                    .expect("the third tab is dirty");
                app.activate_document(&clean, cx)
                    .expect("the clean tab becomes active");

                assert!(
                    !app.should_close_window(cx),
                    "a dirty inactive tab must still prompt"
                );
                assert_eq!(
                    app.active_document
                        .as_ref()
                        .map(|document| document.doc_id.clone()),
                    Some(second.clone()),
                    "the first dirty tab is activated"
                );
                assert_eq!(app.state.read(cx).active_dialog, Some(DialogId::DirtyClose));
                assert_eq!(
                    app.pending_close,
                    Some(super::super::CloseIntent::Window {
                        doc_id: second.clone()
                    })
                );

                app.dirty_close_discard(cx);
                assert!(
                    !app.pending_window_close,
                    "a remaining dirty tab must prompt before the window closes"
                );
                assert_eq!(
                    app.active_document
                        .as_ref()
                        .map(|document| document.doc_id.clone()),
                    Some(third.clone())
                );
                assert_eq!(app.state.read(cx).active_dialog, Some(DialogId::DirtyClose));

                app.dirty_close_discard(cx);
                assert!(
                    app.pending_window_close,
                    "the window close is armed after the last dirty tab"
                );
            });
        })
        .expect("test window remains open");
    }

    /// A chained window close keeps the displaced consent prompt until the
    /// whole window is resolved; Cancel on a later tab restores it.
    #[cfg(feature = "agent-bridge")]
    #[gpui_kit::test]
    fn a_chained_window_close_keeps_the_displaced_consent_prompt(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        let (window, content) = mount_commands_test_app(cx);
        cx.update_window(window.into(), |_, _, cx| {
            content.update(cx, |app, cx| {
                app.install_test_document(cx);
                let first = app
                    .active_document
                    .as_ref()
                    .expect("the test document is installed")
                    .doc_id
                    .clone();
                app.create_document(8, 8, cx).expect("second tab");
                let second = app
                    .active_document
                    .as_ref()
                    .expect("second tab is active")
                    .doc_id
                    .clone();
                app.sessions
                    .mark_dirty(&second)
                    .expect("the second tab is dirty");
                app.sessions
                    .mark_dirty(&first)
                    .expect("the first tab is dirty");
                app.state.update(cx, |state, cx| {
                    state.open_dialog(DialogId::AgentConsent);
                    cx.notify();
                });

                assert!(!app.should_close_window(cx));
                assert!(
                    app.pending_bridge_consent,
                    "the first close records the displaced consent prompt"
                );

                app.dirty_close_discard(cx);
                assert_eq!(
                    app.state.read(cx).active_dialog,
                    Some(DialogId::DirtyClose),
                    "the remaining dirty tab is prompted"
                );

                app.dirty_close_cancel(cx);
                assert_eq!(
                    app.state.read(cx).active_dialog,
                    Some(DialogId::AgentConsent),
                    "Cancel restores the displaced consent prompt"
                );
            });
        })
        .expect("test window remains open");
    }

    /// Print Now restores the displaced consent prompt before it attempts the
    /// print.
    #[cfg(feature = "agent-bridge")]
    #[gpui_kit::test]
    fn print_now_restores_a_displaced_consent_prompt(cx: &mut gpui_kit::TestAppContext) {
        let (window, content) = mount_commands_test_app(cx);
        cx.update_window(window.into(), |_, _, cx| {
            content.update(cx, |app, cx| {
                app.state.update(cx, |state, cx| {
                    state.open_dialog(DialogId::AgentConsent);
                    cx.notify();
                });
                app.open_print_dialog_with_printers(Ok(Vec::new()), cx);
                assert_eq!(app.state.read(cx).active_dialog, Some(DialogId::Print));

                app.print_now(cx);
                app.close_active_dialog(cx);

                assert_eq!(
                    app.state.read(cx).active_dialog,
                    Some(DialogId::AgentConsent),
                    "closing print restores the displaced consent prompt"
                );
            });
        })
        .expect("test window remains open");
    }

    /// A clean close closes the document and then restores the consent prompt
    /// it displaced; closing Print does the same.
    #[cfg(feature = "agent-bridge")]
    #[gpui_kit::test]
    fn clean_close_closes_document_and_restores_consent_prompt(cx: &mut gpui_kit::TestAppContext) {
        let (window, content) = mount_commands_test_app(cx);
        cx.update_window(window.into(), |_, _, cx| {
            content.update(cx, |app, cx| {
                app.install_test_document(cx);
                let doc_id = app
                    .active_document
                    .as_ref()
                    .expect("the test document is installed")
                    .doc_id
                    .clone();
                assert!(
                    !app.sessions
                        .get(&doc_id)
                        .expect("the test session is registered")
                        .is_dirty(),
                    "the test document must take the clean-close branch"
                );
                app.state.update(cx, |state, cx| {
                    state.open_dialog(DialogId::AgentConsent);
                    cx.notify();
                });

                app.close_document_action(&CloseDocument, cx);

                assert!(app.active_document.is_none(), "the document must close");
                assert!(!app.state.read(cx).has_document);
                assert_eq!(
                    app.state.read(cx).active_dialog,
                    Some(DialogId::AgentConsent)
                );

                app.open_print_dialog_with_printers(Ok(Vec::new()), cx);
                assert_eq!(app.state.read(cx).active_dialog, Some(DialogId::Print));
                app.close_active_dialog(cx);
                assert_eq!(
                    app.state.read(cx).active_dialog,
                    Some(DialogId::AgentConsent),
                    "closing Print must restore the displaced consent prompt"
                );
            });
        })
        .expect("test window remains open");
    }

    /// Closing or confirming Export releases the consent prompt it displaced.
    #[cfg(feature = "agent-bridge")]
    #[gpui_kit::test]
    fn export_dialog_restores_displaced_consent(cx: &mut gpui_kit::TestAppContext) {
        let (window, content) = mount_commands_test_app(cx);
        cx.update_window(window.into(), |_, _, cx| {
            content.update(cx, |app, cx| {
                app.install_test_document(cx);
                app.state.update(cx, |state, cx| {
                    state.open_dialog(DialogId::AgentConsent);
                    cx.notify();
                });

                app.export_document_action(&ExportDocument, cx);
                assert_eq!(app.state.read(cx).active_dialog, Some(DialogId::Export));
                app.close_active_dialog(cx);
                let restored_on_close =
                    app.state.read(cx).active_dialog == Some(DialogId::AgentConsent);

                app.export_document_action(&ExportDocument, cx);
                app.export_now(cx);
                app.state
                    .update(cx, |state, _| state.export_in_progress = false);
                app.close_active_dialog(cx);
                let restored_on_confirm =
                    app.state.read(cx).active_dialog == Some(DialogId::AgentConsent);

                assert!(
                    restored_on_close,
                    "closing Export restores the displaced consent prompt"
                );
                assert!(
                    restored_on_confirm,
                    "confirming Export restores the displaced consent prompt"
                );
            });
        })
        .expect("test window remains open");
    }

    /// Cancel and Create both release the consent prompt New Document
    /// displaced.
    #[cfg(feature = "agent-bridge")]
    #[gpui_kit::test]
    fn new_document_restores_displaced_consent(cx: &mut gpui_kit::TestAppContext) {
        let (window, content) = mount_commands_test_app(cx);
        cx.update_window(window.into(), |_, _, cx| {
            content.update(cx, |app, cx| {
                app.state.update(cx, |state, cx| {
                    state.open_dialog(DialogId::AgentConsent);
                    cx.notify();
                });

                app.new_document_action(&NewDocumentAction, cx);
                assert_eq!(
                    app.state.read(cx).active_dialog,
                    Some(DialogId::NewDocument)
                );
                app.close_new_document(cx);
                let restored_on_cancel =
                    app.state.read(cx).active_dialog == Some(DialogId::AgentConsent);

                app.state.update(cx, |state, cx| {
                    state.open_dialog(DialogId::AgentConsent);
                    cx.notify();
                });
                app.new_document_action(&NewDocumentAction, cx);
                app.create_new_document(cx);
                let restored_on_create =
                    app.state.read(cx).active_dialog == Some(DialogId::AgentConsent);

                assert!(
                    restored_on_cancel,
                    "cancelling New Document restores the displaced consent prompt"
                );
                assert!(
                    restored_on_create,
                    "creating a document restores the displaced consent prompt"
                );
            });
        })
        .expect("test window remains open");
    }

    /// New Document keeps the startup Recovery prompt, which owns the window
    /// until the user picks.
    #[gpui_kit::test]
    fn new_document_does_not_replace_the_recovery_prompt(cx: &mut gpui_kit::TestAppContext) {
        let (window, content) = mount_commands_test_app(cx);
        cx.update_window(window.into(), |_, _, cx| {
            content.update(cx, |app, cx| {
                app.state.update(cx, |state, cx| {
                    state.open_dialog(DialogId::Recovery);
                    cx.notify();
                });

                app.new_document_action(&NewDocumentAction, cx);

                assert_eq!(
                    app.state.read(cx).active_dialog,
                    Some(DialogId::Recovery),
                    "Ctrl+N must not cover the recovery choice"
                );
                assert!(
                    app.state.read(cx).new_document.is_none(),
                    "no New Document session starts while Recovery is open"
                );
            });
        })
        .expect("test window remains open");
    }

    /// Print, Export and Close keep the startup Recovery prompt, which owns
    /// the window until the user picks.
    #[gpui_kit::test]
    fn global_shortcuts_do_not_replace_the_recovery_prompt(cx: &mut gpui_kit::TestAppContext) {
        let (window, content) = mount_commands_test_app(cx);
        cx.update_window(window.into(), |_, _, cx| {
            content.update(cx, |app, cx| {
                app.install_test_document(cx);
                app.state.update(cx, |state, cx| {
                    state.open_dialog(DialogId::Recovery);
                    cx.notify();
                });

                app.export_document_action(&ExportDocument, cx);
                assert_eq!(
                    app.state.read(cx).active_dialog,
                    Some(DialogId::Recovery),
                    "Ctrl+Alt+E must not cover the recovery choice"
                );

                app.print_document_action(&PrintDocument, cx);
                assert_eq!(
                    app.state.read(cx).active_dialog,
                    Some(DialogId::Recovery),
                    "Ctrl+P must not cover the recovery choice"
                );

                app.close_document_action(&CloseDocument, cx);
                assert!(
                    app.active_document.is_some(),
                    "Ctrl+W must not close the startup document while Recovery is open"
                );
                assert_eq!(app.state.read(cx).active_dialog, Some(DialogId::Recovery));
            });
        })
        .expect("test window remains open");
    }

    /// A replaced consent prompt returns when the dialog closes.
    #[cfg(feature = "agent-bridge")]
    #[gpui_kit::test]
    fn resize_restores_a_displaced_consent_prompt(cx: &mut gpui_kit::TestAppContext) {
        let (window, content) = mount_commands_test_app(cx);
        cx.update_window(window.into(), |_, window, cx| {
            content.update(cx, |app, cx| {
                dirty_document_with_consent(app, cx);
                app.begin_resize_canvas(window, cx).expect("resize opens");
                assert_eq!(
                    app.state.read(cx).active_dialog,
                    Some(DialogId::ResizeCanvas)
                );
                app.cancel_resize_canvas(cx);
                assert_eq!(
                    app.state.read(cx).active_dialog,
                    Some(DialogId::AgentConsent),
                    "cancelling Resize restores the displaced consent prompt"
                );
            });
        })
        .expect("test window remains open");
    }

    #[test]
    fn paper_resolver_prefers_driver_list_and_falls_back_on_error_or_empty() {
        let mut print = crate::state::PrintState::default();
        assert_eq!(active_print_papers(&print).len(), PRINT_PAPERS.len());

        let custom = PaperSize {
            name: "Envelope".to_string(),
            index: 20,
            width_mm: 110.0,
            height_mm: 220.0,
        };
        apply_print_papers(&mut print, Some(vec![custom.clone()]), None);
        assert_eq!(selected_print_paper(&print), custom);

        // Error outranks a stored list and falls back to PRINT_PAPERS.
        print.papers_error = Some("spooler busy".to_string());
        assert_eq!(active_print_papers(&print).len(), PRINT_PAPERS.len());
        assert_eq!(selected_print_paper(&print).name, "A4");

        // Non-positive and oversized custom driver papers are filtered out; empty falls back.
        apply_print_papers(
            &mut print,
            Some(vec![
                PaperSize {
                    name: "Zero".to_string(),
                    index: DMPAPER_USER,
                    width_mm: 0.0,
                    height_mm: 200.0,
                },
                PaperSize {
                    name: "Oversized Custom".to_string(),
                    index: DMPAPER_USER,
                    width_mm: 210.0,
                    height_mm: 4000.0,
                },
            ]),
            None,
        );
        assert!(print.papers.as_ref().is_some_and(Vec::is_empty));
        assert_eq!(selected_print_paper(&print).name, "A4");
    }

    #[test]
    fn max_print_margin_always_passes_print_settings_validation() {
        let mut settings = PrintSettings::default();
        settings.set_paper(11, 148.0, 210.0);
        let (page_w, page_h) = settings.oriented_dimensions();
        let max_margin = max_print_margin_mm(page_w, page_h);
        settings.set_layout(max_margin, true, true, 100);
        assert!(max_margin * 2.0 < page_w.min(page_h));
        assert!(settings.validate_for_test().is_ok());
    }
}
