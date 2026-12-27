//! The auto-save timer: on every interval each dirty session is captured on
//! the UI thread and written to the app-cache autosave store in the
//! background. The status is surfaced in the footer; failure never closes or
//! mutates a document.

use std::path::Path;
use std::time::Duration;

use gpui_kit::{AppContext as _, Context};

use crate::services::autosave::{AutosaveArchive, AutosaveStore};
use crate::services::document::DocumentSaveSnapshot;
use crate::services::error::ServiceError;
use crate::services::file_io::FileIo;
use crate::services::save_stream::SaveStream;
use crate::services::settings::SettingsStore;
use crate::state::{AutosaveStatus, RecoveryEntry};

use super::App;

/// Bounded wait so quitting never freezes the UI thread for long.
const QUIT_FLUSH_TIMEOUT: Duration = Duration::from_secs(3);

/// One document captured for an off-thread autosave write.
struct AutosaveJob {
    doc_id: String,
    display_name: String,
    session_id: u64,
    save_count: u64,
    revision: u64,
    snapshot: DocumentSaveSnapshot,
}

/// The write outcome returned to the UI thread for one captured document.
struct AutosaveResult {
    job: AutosaveJob,
    outcome: Result<AutosaveArchive, ServiceError>,
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

impl App {
    /// Write every dirty session now and project the outcome into the footer.
    #[cfg(test)]
    pub(crate) fn autosave_now(&mut self, cache_root: &Path, cx: &mut Context<Self>) {
        self.state.update(cx, |state, _| {
            state.autosave_status = AutosaveStatus::Saving;
            state.autosave_error = None;
        });
        cx.notify();
        match self.autosave_dirty_sessions(cache_root) {
            Ok(_) => {
                self.state.update(cx, |state, _| {
                    state.autosave_status = AutosaveStatus::Saved;
                });
            }
            Err(error) => {
                self.state.update(cx, |state, _| {
                    state.autosave_status = AutosaveStatus::Error;
                    state.autosave_error = Some(error.to_string());
                });
            }
        }
        cx.notify();
    }

    /// Write every dirty session to the app-cache autosave store and return how
    /// many archives were written.
    ///
    /// `cache_root` is injected so a test never writes the real user cache. Each
    /// session is written on its own: one document whose snapshot fails must not
    /// stop the other dirty sessions from being snapshotted, and no session's
    /// dirty flag is cleared here.
    pub(crate) fn autosave_dirty_sessions(
        &mut self,
        cache_root: &Path,
    ) -> Result<usize, ServiceError> {
        let file_io = self.ensure_file_io().map_err(ServiceError::Internal)?;
        let store = AutosaveStore::new(cache_root);
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_millis() as u64)
            .unwrap_or(0);
        let mut saved = 0;
        let mut first_error = None;
        for session in self.sessions.dirty_sessions() {
            match store.autosave(
                session.doc_id(),
                session,
                file_io.as_ref(),
                &SaveStream,
                now_ms,
            ) {
                Ok(true) => saved += 1,
                Ok(false) => {}
                Err(error) => {
                    if first_error.is_none() {
                        first_error = Some(error);
                    }
                }
            }
        }
        match first_error {
            Some(error) => Err(error),
            None => Ok(saved),
        }
    }

    /// Start the autosave loop when an app-cache directory exists.
    pub(crate) fn start_autosave_timer(&mut self, cx: &mut Context<Self>) {
        // Tests mount the app without a cache root; they must not write the
        // real user cache or inherit a recovery prompt from another run.
        let Some(cache_root) = self.autosave_cache_root.clone() else {
            return;
        };
        // Opportunistic 7-day cleanup for stale autosaves (best effort).
        let _ = AutosaveStore::new(&cache_root).cleanup_stale(now_ms());
        self.restart_autosave_timer(cx);
    }

    /// Drop the running loop and start one for the current interval.
    fn restart_autosave_timer(&mut self, cx: &mut Context<Self>) {
        self.autosave_task = None;
        if self.autosave_interval_secs == 0 {
            return;
        }
        let Some(cache_root) = self.autosave_cache_root.clone() else {
            return;
        };
        let task = cx.spawn(async move |weak, cx| {
            loop {
                let secs = match weak.update(cx, |app, _| app.autosave_interval_secs) {
                    Ok(secs) => secs,
                    Err(_) => break,
                };
                if secs == 0 {
                    break;
                }
                cx.background_executor()
                    .timer(Duration::from_secs(secs))
                    .await;
                let root = cache_root.clone();
                if weak
                    .update(cx, |app, cx| app.autosave_async(&root, cx))
                    .is_err()
                {
                    break;
                }
            }
        });
        self.autosave_task = Some(task);
    }

    /// Apply an autosave interval and persist it. `0` is Off.
    pub(crate) fn set_autosave_interval(&mut self, secs: u64, cx: &mut Context<Self>) {
        let secs = if crate::services::autosave::INTERVAL_CHOICES.contains(&secs) {
            secs
        } else {
            crate::services::autosave::DEFAULT_INTERVAL_SECS
        };
        self.autosave_interval_secs = secs;
        if let Some(settings) = &self.settings {
            settings.write(crate::services::autosave::INTERVAL_KEY, &secs.to_string());
        }
        self.restart_autosave_timer(cx);
        self.refresh_performance_snapshot(cx);
        cx.notify();
    }

    /// Captures dirty sessions in O(1) and writes them off the UI thread.
    pub(crate) fn autosave_async(&mut self, cache_root: &Path, cx: &mut Context<Self>) {
        if self.autosave_in_flight {
            return;
        }
        let file_io = match self.ensure_file_io() {
            Ok(file_io) => file_io,
            Err(error) => {
                self.set_autosave_error(ServiceError::Internal(error), cx);
                return;
            }
        };
        let mut jobs = Vec::new();
        let mut capture_error = None;
        for session in self.sessions.dirty_sessions() {
            match session.loaded_document().save_snapshot() {
                Ok(snapshot) => jobs.push(AutosaveJob {
                    doc_id: session.doc_id().to_owned(),
                    display_name: session.display_name().to_owned(),
                    session_id: session.session_id(),
                    save_count: session.save_count(),
                    revision: session.revision(),
                    snapshot,
                }),
                Err(error) => {
                    if capture_error.is_none() {
                        capture_error = Some(error);
                    }
                }
            }
        }
        if jobs.is_empty() {
            if let Some(error) = capture_error {
                self.set_autosave_error(error, cx);
            }
            return;
        }
        let cache_root = cache_root.to_path_buf();
        let cancel_slot = crate::state::CancelSlot::new();
        let cancel_flag = cancel_slot.flag();
        self.autosave_in_flight = true;
        self.autosave_superseded = false;
        self.autosave_cancel = Some(cancel_slot.clone());
        self.state.update(cx, |state, _| {
            state.autosave_cancel = Some(cancel_slot);
            state.autosave_status = AutosaveStatus::Saving;
            state.autosave_error = None;
        });
        cx.notify();
        cx.spawn(async move |weak, cx| {
            for job in jobs {
                if cancel_flag.load(std::sync::atomic::Ordering::Relaxed) {
                    break;
                }
                let store = AutosaveStore::new(&cache_root);
                let file_io = file_io.clone();
                let job_cancel = std::sync::Arc::clone(&cancel_flag);
                let result = cx
                    .background_spawn(async move {
                        let outcome = store.write_archive_snapshot_cancellable(
                            &job.doc_id,
                            &job.snapshot,
                            file_io.as_ref(),
                            &SaveStream,
                            Some(job_cancel.as_ref()),
                        );
                        AutosaveResult { job, outcome }
                    })
                    .await;
                if weak
                    .update(cx, |app, cx| {
                        app.record_autosave_result(&cache_root, result, cx)
                    })
                    .is_err()
                {
                    return;
                }
            }
            let _ = weak.update(cx, |app, cx| app.finish_autosave(capture_error, cx));
        })
        .detach();
    }

    pub(crate) fn cancel_in_flight_autosave(&mut self, cx: &mut Context<Self>) {
        if !self.autosave_in_flight {
            return;
        }
        self.autosave_superseded = true;
        if let Some(cancel) = self.autosave_cancel.as_ref() {
            cancel.cancel();
        }
        self.state.update(cx, |state, _| {
            if let Some(cancel) = state.autosave_cancel.as_ref() {
                cancel.cancel();
            }
            if state.autosave_status == AutosaveStatus::Saving {
                state.autosave_status = AutosaveStatus::Idle;
            }
        });
        cx.notify();
    }

    /// Records one completed archive, or drops it when a save, reopen, or close
    /// superseded the capture.
    fn record_autosave_result(
        &mut self,
        cache_root: &Path,
        result: AutosaveResult,
        cx: &mut Context<Self>,
    ) {
        if self.autosave_superseded {
            return;
        }
        let AutosaveResult { job, outcome } = result;
        let store = AutosaveStore::new(cache_root);
        match outcome {
            Ok(AutosaveArchive { warning }) => {
                // A session out for background work is still live; keep its recovery archive.
                let reserved = self.sessions.is_reserved(&job.doc_id);
                let keep = reserved
                    || self.sessions.get(&job.doc_id).is_some_and(|session| {
                        !session.is_closed()
                            && session.is_dirty()
                            && session.saved_revision() <= job.revision
                            && session.session_id() == job.session_id
                            && session.save_count() == job.save_count
                    });
                if !keep {
                    match store.remove_orphan_archive(&job.doc_id) {
                        Ok(()) => self.set_autosave_saved(cx),
                        Err(error) => self.set_autosave_error(error, cx),
                    }
                    return;
                }
                match store.record_manifest_entry(&job.doc_id, &job.display_name, now_ms()) {
                    Ok(()) => match warning {
                        Some(warning) => {
                            self.set_autosave_error(ServiceError::Published(warning), cx)
                        }
                        None => self.set_autosave_saved(cx),
                    },
                    Err(error) => self.set_autosave_error(error, cx),
                }
            }
            Err(ServiceError::Cancelled(_)) => {}
            Err(error) => self.set_autosave_error(error, cx),
        }
    }

    fn finish_autosave(&mut self, capture_error: Option<ServiceError>, cx: &mut Context<Self>) {
        let was_superseded = self.autosave_superseded;
        self.autosave_in_flight = false;
        self.autosave_superseded = false;
        self.autosave_cancel = None;
        self.state.update(cx, |state, _| {
            state.autosave_cancel = None;
        });
        if was_superseded {
            cx.notify();
            return;
        }
        if let Some(error) = capture_error {
            self.set_autosave_error(error, cx);
        } else if self.state.read(cx).autosave_status != AutosaveStatus::Error {
            self.set_autosave_saved(cx);
        }
        cx.notify();
    }

    pub(crate) fn flush_autosaves_for_quit(&mut self, cache_root: &Path) {
        if self.autosave_in_flight {
            self.autosave_superseded = true;
            if let Some(cancel) = self.autosave_cancel.as_ref() {
                cancel.cancel();
            }
        }
        let deadline = std::time::Instant::now() + QUIT_FLUSH_TIMEOUT;
        loop {
            match self.autosave_dirty_sessions(cache_root) {
                Err(ServiceError::Conflict(_)) if std::time::Instant::now() < deadline => {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                _ => break,
            }
        }
    }

    fn set_autosave_saved(&mut self, cx: &mut Context<Self>) {
        self.state.update(cx, |state, _| {
            state.autosave_status = AutosaveStatus::Saved;
            state.autosave_error = None;
        });
        cx.notify();
    }

    fn set_autosave_error(&mut self, error: ServiceError, cx: &mut Context<Self>) {
        self.state.update(cx, |state, _| {
            state.autosave_status = AutosaveStatus::Error;
            state.autosave_error = Some(error.to_string());
        });
        cx.notify();
    }

    /// Offer recoverable autosaves at startup. A malformed/empty manifest
    /// shows nothing; reading it never blocks opening a requested document.
    /// An archive whose document is already on screen, in a state the file was
    /// written at or after, is not offered: it cannot hold work the user has
    /// not got in front of them. An archive that is newer, or whose age cannot
    /// be established, is offered and marked as the document already on screen,
    /// so the choice reads against that document rather than as a new tab.
    pub(crate) fn prepare_recovery_from(&mut self, cache_root: &Path, cx: &mut Context<Self>) {
        let store = AutosaveStore::new(cache_root);
        let Ok(entries) = store.list() else {
            return;
        };
        if entries.is_empty() {
            return;
        }
        let mut rows = Vec::new();
        for entry in entries.iter() {
            if self.holds_state_of(entry) {
                continue;
            }
            rows.push(RecoveryEntry {
                doc_id: entry.doc_id().to_string(),
                name: entry.display_name().to_string(),
                already_open: self.sessions.get(entry.doc_id()).is_some(),
            });
        }
        if rows.is_empty() {
            return;
        }
        self.state.update(cx, |state, _| {
            state.recovery_entries = rows;
            state.open_dialog(crate::state::DialogId::Recovery);
        });
        cx.notify();
    }

    /// True when an open session's own file already carries this archive's state
    /// or something newer. Identity is the open session's document ID plus that
    /// session's file path, which the boundary canonicalises before it reads it,
    /// never the display name. Recency is that file's last-modified time against
    /// the archive's write time. Anything unreadable, an archive with no recorded
    /// time, a document with no file behind it, or a timestamp the OS will not
    /// give, stays offered: a missing signal must not be read as stale, because
    /// the archive can be the only copy of unsaved work.
    fn holds_state_of(&mut self, entry: &crate::services::autosave::AutosaveEntry) -> bool {
        let Some(saved_at) = entry.unix_ms() else {
            return false;
        };
        let Some(source_path) = self
            .sessions
            .get(entry.doc_id())
            .and_then(|session| session.source_path())
            .map(|path| path.to_path_buf())
        else {
            return false;
        };
        let Ok(files) = self.ensure_file_io() else {
            return false;
        };
        let Ok(modified_ms) = files.modified_ms(&source_path) else {
            return false;
        };
        saved_at <= modified_ms
    }

    /// Open every recoverable autosave as a new unsaved tab and drop the ones
    /// that opened. The recovered document has no source path, so a later
    /// Ctrl+S prompts Save As instead of overwriting the recovery file.
    ///
    /// Each entry is restored on its own: an archive that cannot be read
    /// keeps the other archives restorable and keeps its own file in the store
    /// so the next start offers it again.
    pub(crate) fn restore_autosaves_from(&mut self, cache_root: &Path, cx: &mut Context<Self>) {
        let store = AutosaveStore::new(cache_root);
        let offered: Vec<String> = self
            .state
            .read(cx)
            .recovery_entries
            .iter()
            .map(|entry| entry.doc_id.clone())
            .collect();
        let outcome = match (store.list(), self.ensure_file_io()) {
            (Ok(entries), Ok(file_io)) => {
                // Only the listed archives; suppressed ones were never offered.
                let entries: Vec<_> = entries
                    .into_iter()
                    .filter(|entry| offered.iter().any(|doc_id| doc_id == entry.doc_id()))
                    .collect();
                let total = entries.len();
                let mut restored = 0;
                let mut failures: Vec<String> = Vec::new();
                for entry in entries {
                    let name = entry.display_name().to_owned();
                    match self.restore_entry(&store, entry, file_io.as_ref(), cx) {
                        Ok(()) => restored += 1,
                        Err(reason) => failures.push(format!("{name}: {reason}")),
                    }
                }
                (total, restored, failures)
            }
            (Ok(entries), Err(error)) => (entries.len(), 0, vec![error]),
            (Err(error), _) => (
                0,
                0,
                vec![format!("cannot read the autosave manifest: {error}")],
            ),
        };
        self.state.update(cx, |state, _| {
            state.active_dialog = None;
            state.recovery_entries.clear();
        });
        let (total, restored, failures) = outcome;
        match failures.is_empty() {
            true => self.set_status_error(None, cx),
            false => {
                let summary = if restored == 0 {
                    format!("Recovery: {}", failures.join("; "))
                } else {
                    format!(
                        "Recovery: {restored} of {total} restored; {}",
                        failures.join("; ")
                    )
                };
                self.set_status_error(Some(summary), cx);
            }
        }
        self.project_tabs(cx);
        self.maybe_show_pending_bridge_consent(cx);
        cx.notify();
    }

    /// Restore one entry and remove only that entry's archive once it is open.
    fn restore_entry(
        &mut self,
        store: &AutosaveStore,
        entry: crate::services::autosave::AutosaveEntry,
        file_io: &dyn FileIo,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let path = store
            .recovery_path(&entry)
            .map_err(|error| format!("cannot resolve the recovery file: {error}"))?;
        file_io
            .approve_path(&path)
            .map_err(|error| format!("cannot approve the recovery file: {error}"))?;
        let (loaded, canvas) = Self::prepare_startup_document(&path, file_io)?;
        self.install_document(loaded, canvas, None, cx)
            .map_err(|error| format!("cannot open the recovered document: {error}"))?;
        self.sessions
            .mark_dirty(entry.doc_id())
            .map_err(|error| format!("cannot mark the recovered document unsaved: {error}"))?;
        store
            .clear_one(entry.doc_id())
            .map(|_| ())
            .map_err(|error| format!("opened, but its autosave file stayed: {error}"))
    }

    /// Decline for good: clear the listed archives so the prompt does not return.
    ///
    /// A suppressed archive stays on disk. `holds_state_of` hides a row only when
    /// an open session provably holds the same or newer state, and the user never
    /// sees that row, so no choice of theirs can cover deleting it. Clearing the
    /// whole store here would destroy the copy that suppression left behind.
    pub(crate) fn decline_autosaves(&mut self, cx: &mut Context<Self>) {
        let cache_root = self.autosave_cache_root.clone();
        if let Some(cache_root) = cache_root {
            let store = AutosaveStore::new(&cache_root);
            let listed: Vec<String> = self
                .state
                .read(cx)
                .recovery_entries
                .iter()
                .map(|entry| entry.doc_id.clone())
                .collect();
            let mut failed = Vec::new();
            for doc_id in &listed {
                if let Err(error) = store.clear_one(doc_id) {
                    failed.push(format!("{doc_id}: {error}"));
                }
            }
            if !failed.is_empty() {
                self.set_status_error(Some(format!("Recovery: {}", failed.join("; "))), cx);
            }
        }
        self.state.update(cx, |state, _| {
            state.active_dialog = None;
            state.recovery_entries.clear();
        });
        self.maybe_show_pending_bridge_consent(cx);
        cx.notify();
    }

    /// Startup entry point using the resolved app cache directory.
    pub(crate) fn prepare_startup_recovery(&mut self, cx: &mut Context<Self>) {
        if let Some(root) = self.autosave_cache_root.clone() {
            self.prepare_recovery_from(&root, cx);
        }
    }

    pub(crate) fn restore_autosaves(&mut self, cx: &mut Context<Self>) {
        if let Some(root) = self.autosave_cache_root.clone() {
            self.restore_autosaves_from(&root, cx);
        }
    }

    /// Point the store at a directory the test owns, so a mounted prompt
    /// exercises the real buttons without touching the user cache.
    #[cfg(test)]
    pub(crate) fn use_autosave_cache_root_for_test(&mut self, root: std::path::PathBuf) {
        self.autosave_cache_root = Some(root);
    }
}
