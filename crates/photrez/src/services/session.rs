use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::services::document::LoadedDocument;
use crate::services::error::ServiceError;
use crate::services::file_io::FileIo;
use crate::services::ptz_limits;
use crate::services::save_stream::SaveStream;

static NEXT_SESSION_ID: AtomicU64 = AtomicU64::new(1);

pub(crate) struct DocumentSession {
    doc_id: String,
    display_name: String,
    source_path: Option<PathBuf>,
    /// Monotonic identity: a reopened document is a different session.
    session_id: u64,
    /// Saves that wrote the file; any save invalidates an older autosave capture.
    save_count: u64,
    revision: u64,
    saved_revision: u64,
    saved_marker: Option<HistoryMarker>,
    /// A change that no history entry records (a new document's initial
    /// identity, or a test-forced dirty flag). Only save clears it.
    dirty_override: bool,
    closed: bool,
    loaded: LoadedDocument,
}

/// The history position a save wrote. Undo or redo that returns here is clean,
/// even though the revision counter moved.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct HistoryMarker {
    cursor: u64,
    tip_seq: Option<u64>,
    /// Floor at the cursor when the marker was taken: `None` is the document
    /// base, `Some(seq)` is the after-state of an entry a trim dropped.
    floor_seq: Option<u64>,
}

impl DocumentSession {
    fn new(
        loaded: LoadedDocument,
        display_name: String,
        source_path: Option<PathBuf>,
    ) -> Result<Self, ServiceError> {
        let has_file_baseline = source_path.is_some();
        let mut session = Self {
            doc_id: loaded.document_id().to_owned(),
            display_name,
            source_path,
            session_id: NEXT_SESSION_ID.fetch_add(1, Ordering::Relaxed),
            save_count: 0,
            revision: 0,
            saved_revision: 0,
            saved_marker: None,
            dirty_override: false,
            closed: false,
            loaded,
        };
        if has_file_baseline {
            session.saved_marker = session.current_marker();
        }
        Ok(session)
    }

    pub(crate) fn doc_id(&self) -> &str {
        &self.doc_id
    }

    pub(crate) fn display_name(&self) -> &str {
        &self.display_name
    }

    pub(crate) fn source_path(&self) -> Option<&Path> {
        self.source_path.as_deref()
    }

    pub(crate) fn session_id(&self) -> u64 {
        self.session_id
    }

    pub(crate) fn save_count(&self) -> u64 {
        self.save_count
    }

    pub(crate) fn revision(&self) -> u64 {
        self.revision
    }

    pub(crate) fn saved_revision(&self) -> u64 {
        self.saved_revision
    }

    pub(crate) fn is_dirty(&self) -> bool {
        if self.dirty_override {
            return true;
        }
        match self.saved_marker {
            Some(_) => !self.at_saved_marker(),
            None => self.revision != self.saved_revision,
        }
    }

    /// Whether the current state is exactly the saved one. A saved entry that
    /// a trim removed is unreachable, and a saved floor that moved is a
    /// different state even at cursor 0.
    fn at_saved_marker(&self) -> bool {
        let Some(saved) = self.saved_marker else {
            return false;
        };
        let query = self.loaded.document.history_query();
        match saved.tip_seq {
            Some(seq) => query
                .entries
                .iter()
                .position(|entry| entry.seq == seq)
                .is_some_and(|index| query.cursor == index as u64 + 1),
            None => query.cursor == 0 && query.floor_seq == saved.floor_seq,
        }
    }

    fn current_marker(&self) -> Option<HistoryMarker> {
        let query = self.loaded.document.history_query();
        Some(HistoryMarker {
            cursor: query.cursor,
            tip_seq: query
                .cursor
                .checked_sub(1)
                .and_then(|index| query.entries.get(index as usize))
                .map(|entry| entry.seq),
            floor_seq: query.floor_seq,
        })
    }

    /// A history step that lands back on the saved marker is clean; every
    /// other step counts as an edit.
    fn sync_dirty_to_marker(&mut self) -> Result<(), ServiceError> {
        if self.at_saved_marker() {
            self.revision = self.saved_revision;
            return Ok(());
        }
        self.bump_revision().map(|_| ())
    }

    pub(crate) fn is_closed(&self) -> bool {
        self.closed
    }

    pub(crate) fn loaded_document(&self) -> &LoadedDocument {
        &self.loaded
    }

    pub(crate) fn loaded_document_mut(&mut self) -> &mut LoadedDocument {
        &mut self.loaded
    }

    fn ensure_open(&self) -> Result<(), ServiceError> {
        if self.closed {
            Err(ServiceError::Conflict("Document session is closed".into()))
        } else {
            Ok(())
        }
    }

    /// A change no history entry records. It stays dirty until save.
    fn mark_dirty(&mut self) -> Result<u64, ServiceError> {
        self.dirty_override = true;
        self.bump_revision()
    }

    /// A change the history stream records. Returning to the saved marker can
    /// make the document clean again.
    fn mark_history_dirty(&mut self) -> Result<u64, ServiceError> {
        self.bump_revision()
    }

    fn bump_revision(&mut self) -> Result<u64, ServiceError> {
        self.ensure_open()?;
        self.revision = self
            .revision
            .checked_add(1)
            .ok_or_else(|| ServiceError::Internal("Document revision overflow".into()))?;
        Ok(self.revision)
    }

    fn save(
        &mut self,
        files: &dyn FileIo,
        path: &Path,
        save_stream: &SaveStream,
    ) -> Result<(), ServiceError> {
        self.ensure_open()?;
        let revision = self.revision;
        // A confirmed publication whose flush failed still adopts the new
        // source path, but the revision stays unsaved: the next save must
        // target the new path without claiming confirmed durability.
        match self.loaded.save_to(files, path, save_stream) {
            Ok(_) => {}
            Err(ServiceError::Published(message)) => {
                self.source_path = Some(path.to_path_buf());
                // The saved marker still belongs to the old path's
                // history; an undo back to it must not read as clean
                // while this destination's durability is unconfirmed.
                self.dirty_override = true;
                self.save_count = self.save_count.saturating_add(1);
                return Err(ServiceError::Published(message));
            }
            Err(ServiceError::PublishedUnconfirmed(message)) => {
                // Published somewhere through the bound handle, but the
                // old saved marker must not make this session read clean:
                // stay dirty until a confirmed save lands, and keep the
                // old source path (the destination was not adopted).
                self.dirty_override = true;
                self.save_count = self.save_count.saturating_add(1);
                return Err(ServiceError::PublishedUnconfirmed(message));
            }
            Err(error) => return Err(error),
        }
        self.source_path = Some(path.to_path_buf());
        self.saved_revision = revision;
        self.save_count = self.save_count.saturating_add(1);
        let marker = self.current_marker();
        self.saved_marker = marker;
        self.dirty_override = false;
        Ok(())
    }

    fn adopt_saved_file(
        &mut self,
        path: &Path,
        saved_revision: u64,
        display_name: Option<String>,
    ) -> Result<(), ServiceError> {
        self.ensure_open()?;
        self.source_path = Some(path.to_path_buf());
        if let Some(name) = display_name {
            self.display_name = name;
        }
        self.save_count = self.save_count.saturating_add(1);
        if self.revision == saved_revision {
            self.saved_revision = saved_revision;
            self.saved_marker = self.current_marker();
            self.dirty_override = false;
        }
        Ok(())
    }

    fn mark_unconfirmed_save(&mut self, adopt_path: Option<&Path>) -> Result<(), ServiceError> {
        self.ensure_open()?;
        if let Some(path) = adopt_path {
            self.source_path = Some(path.to_path_buf());
        }
        self.dirty_override = true;
        self.save_count = self.save_count.saturating_add(1);
        Ok(())
    }

    fn discard(&mut self) -> Result<(), ServiceError> {
        self.ensure_open()?;
        self.closed = true;
        Ok(())
    }
}

#[derive(Default)]
pub(crate) struct SessionRegistry {
    sessions: HashMap<String, DocumentSession>,
    /// Document ids whose session is out for exclusive background work.
    reserved: std::collections::HashSet<String>,
}

impl SessionRegistry {
    pub(crate) fn open(
        &mut self,
        loaded: LoadedDocument,
        display_name: impl Into<String>,
        source_path: Option<PathBuf>,
    ) -> Result<(), ServiceError> {
        let doc_id = loaded.document_id().to_owned();
        ptz_limits::validate_layer_id(&doc_id)?;
        if self.sessions.contains_key(&doc_id) || self.reserved.contains(&doc_id) {
            return Err(ServiceError::Conflict(
                "Document session is already open".into(),
            ));
        }
        let session = DocumentSession::new(loaded, display_name.into(), source_path)?;
        self.sessions.insert(doc_id, session);
        Ok(())
    }

    pub(crate) fn get(&self, doc_id: &str) -> Option<&DocumentSession> {
        self.sessions.get(doc_id).filter(|session| !session.closed)
    }

    pub(crate) fn get_mut(&mut self, doc_id: &str) -> Option<&mut DocumentSession> {
        self.sessions
            .get_mut(doc_id)
            .filter(|session| !session.closed)
    }

    /// Move one session out for exclusive background work.
    pub(crate) fn take(&mut self, doc_id: &str) -> Option<DocumentSession> {
        let session = self
            .sessions
            .remove(doc_id)
            .filter(|session| !session.closed)?;
        self.reserved.insert(doc_id.to_owned());
        Some(session)
    }

    /// Put a session taken by [`Self::take`] back in place.
    pub(crate) fn restore(&mut self, session: DocumentSession) {
        self.reserved.remove(session.doc_id());
        self.sessions.insert(session.doc_id().to_owned(), session);
    }

    /// Whether a document id is reserved by an in-flight background job.
    pub(crate) fn is_reserved(&self, doc_id: &str) -> bool {
        self.reserved.contains(doc_id)
    }

    /// Register `loaded` in place of the session with the same document ID.
    ///
    /// The replacement is constructed before the old session is removed, so a
    /// validation failure leaves the open session untouched. A dirty session is
    /// never replaced silently.
    pub(crate) fn replace(
        &mut self,
        loaded: LoadedDocument,
        display_name: impl Into<String>,
        source_path: Option<PathBuf>,
    ) -> Result<(), ServiceError> {
        let doc_id = loaded.document_id().to_owned();
        ptz_limits::validate_layer_id(&doc_id)?;
        if self.reserved.contains(&doc_id) {
            return Err(ServiceError::Conflict("Document session is busy".into()));
        }
        if self
            .sessions
            .get(&doc_id)
            .is_some_and(|session| session.is_dirty())
        {
            return Err(ServiceError::Conflict(
                "Document has unsaved changes".into(),
            ));
        }
        let session = DocumentSession::new(loaded, display_name.into(), source_path)?;
        self.sessions.insert(doc_id, session);
        Ok(())
    }

    pub(crate) fn mark_dirty(&mut self, doc_id: &str) -> Result<u64, ServiceError> {
        self.sessions
            .get_mut(doc_id)
            .ok_or_else(|| ServiceError::Conflict("Document session is not open".into()))?
            .mark_dirty()
    }

    pub(crate) fn mark_history_dirty(&mut self, doc_id: &str) -> Result<u64, ServiceError> {
        self.sessions
            .get_mut(doc_id)
            .ok_or_else(|| ServiceError::Conflict("Document session is not open".into()))?
            .mark_history_dirty()
    }

    pub(crate) fn sync_dirty_to_marker(&mut self, doc_id: &str) -> Result<(), ServiceError> {
        self.sessions
            .get_mut(doc_id)
            .ok_or_else(|| ServiceError::Conflict("Document session is not open".into()))?
            .sync_dirty_to_marker()
    }

    pub(crate) fn save(
        &mut self,
        doc_id: &str,
        files: &dyn FileIo,
        path: &Path,
        save_stream: &SaveStream,
    ) -> Result<(), ServiceError> {
        self.sessions
            .get_mut(doc_id)
            .ok_or_else(|| ServiceError::Conflict("Document session is not open".into()))?
            .save(files, path, save_stream)
    }

    pub(crate) fn adopt_saved_file(
        &mut self,
        doc_id: &str,
        path: &Path,
        saved_revision: u64,
        display_name: Option<String>,
    ) -> Result<(), ServiceError> {
        self.sessions
            .get_mut(doc_id)
            .ok_or_else(|| ServiceError::Conflict("Document session is not open".into()))?
            .adopt_saved_file(path, saved_revision, display_name)
    }

    pub(crate) fn mark_unconfirmed_save(
        &mut self,
        doc_id: &str,
        adopt_path: Option<&Path>,
    ) -> Result<(), ServiceError> {
        self.sessions
            .get_mut(doc_id)
            .ok_or_else(|| ServiceError::Conflict("Document session is not open".into()))?
            .mark_unconfirmed_save(adopt_path)
    }

    pub(crate) fn discard(&mut self, doc_id: &str) -> Result<(), ServiceError> {
        let session = self
            .sessions
            .get_mut(doc_id)
            .ok_or_else(|| ServiceError::Conflict("Document session is not open".into()))?;
        session.discard()?;
        self.sessions.remove(doc_id);
        Ok(())
    }

    pub(crate) fn dirty_sessions(&self) -> Vec<&DocumentSession> {
        let mut dirty = self
            .sessions
            .values()
            .filter(|session| !session.closed && session.is_dirty())
            .collect::<Vec<_>>();
        dirty.sort_by(|left, right| left.doc_id.cmp(&right.doc_id));
        dirty
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;

    use crate::services::document::load_document_candidate;
    use crate::services::error::ServiceError;
    use crate::services::file_io::{FileIo, LocalFileIo};
    use crate::services::save_stream::SaveStream;
    use crate::services::session::SessionRegistry;

    const FIXTURE: &[u8] = include_bytes!("../../tests/fixtures/bounded-raster.ptz");

    use crate::test_support::ScratchDirectory as TestDirectory;

    fn session_fixture() -> (TestDirectory, LocalFileIo, SessionRegistry, PathBuf) {
        let directory = TestDirectory::new();
        let files = LocalFileIo::new(directory.path(), directory.path().join("approvals.json"))
            .expect("file service opens");
        let source_path = directory.path().join("source.ptz");
        fs::write(&source_path, FIXTURE).expect("fixture is copied");
        files
            .approve_path(&source_path)
            .expect("fixture is approved");
        let loaded = load_document_candidate(&files, &source_path).expect("fixture loads");
        let mut registry = SessionRegistry::default();
        registry
            .open(loaded, "Fixture", Some(source_path.clone()))
            .expect("session opens");
        (directory, files, registry, source_path)
    }

    #[test]
    fn dirty_revision_is_tracked_and_enumerated() {
        let (_directory, _files, mut registry, _) = session_fixture();
        assert_eq!(registry.get("bounded-raster-doc").unwrap().revision(), 0);
        assert!(!registry.get("bounded-raster-doc").unwrap().is_dirty());

        assert_eq!(registry.mark_dirty("bounded-raster-doc").unwrap(), 1);
        assert_eq!(registry.mark_dirty("bounded-raster-doc").unwrap(), 2);
        let session = registry.get("bounded-raster-doc").unwrap();
        assert_eq!(session.revision(), 2);
        assert_eq!(session.saved_revision(), 0);
        assert!(session.is_dirty());
        assert_eq!(
            registry
                .dirty_sessions()
                .iter()
                .map(|session| session.doc_id())
                .collect::<Vec<_>>(),
            ["bounded-raster-doc"]
        );
    }

    #[test]
    fn successful_save_updates_path_after_archive_finalizes() {
        let (directory, files, mut registry, _) = session_fixture();
        registry.mark_dirty("bounded-raster-doc").unwrap();
        let target = directory.path().join("saved.ptz");
        registry
            .save("bounded-raster-doc", &files, &target, &SaveStream)
            .expect("save completes");

        let file = fs::File::open(&target).expect("final archive exists");
        let mut archive = zip::ZipArchive::new(file).expect("final archive is complete");
        assert!(archive.by_name("document.json").is_ok());
        let session = registry.get("bounded-raster-doc").unwrap();
        assert_eq!(session.source_path(), Some(target.as_path()));
        assert_eq!(session.revision(), 1);
        assert_eq!(session.saved_revision(), 1);
        assert!(!session.is_dirty());
    }

    #[test]
    fn failed_save_preserves_path_dirty_and_open_state() {
        let (directory, files, mut registry, source_path) = session_fixture();
        registry.mark_dirty("bounded-raster-doc").unwrap();
        let target = directory.path().join("rejected.png");
        let error = registry
            .save("bounded-raster-doc", &files, &target, &SaveStream)
            .expect_err("non-project target is rejected");
        assert_eq!(error.code(), "E_VALIDATION");
        assert!(!target.exists());

        let session = registry.get("bounded-raster-doc").unwrap();
        assert_eq!(session.source_path(), Some(source_path.as_path()));
        assert_eq!(session.revision(), 1);
        assert_eq!(session.saved_revision(), 0);
        assert!(session.is_dirty());
        assert!(!session.is_closed());
    }

    #[test]
    fn published_save_as_adopts_the_path_but_stays_dirty_until_confirmed() {
        // A confirmed publication whose flush failed adopts the new path but
        // stays dirty: returning to the old saved marker must not read as
        // clean, and only a confirmed save clears the state.
        let (directory, files, mut registry, _source) = session_fixture();
        registry
            .save(
                "bounded-raster-doc",
                &files,
                &directory.path().join("first.ptz"),
                &SaveStream,
            )
            .expect("the first save confirms");
        assert_eq!(registry.get("bounded-raster-doc").unwrap().save_count(), 1);
        crate::services::save_stream::fail_next_parent_sync();
        let target = directory.path().join("saveas.ptz");
        let error = registry
            .save("bounded-raster-doc", &files, &target, &SaveStream)
            .expect_err("the injected flush failure is reported");
        assert!(matches!(error, ServiceError::Published(_)), "{error}");

        let session = registry.get("bounded-raster-doc").unwrap();
        assert_eq!(session.source_path(), Some(target.as_path()));
        assert!(session.is_dirty(), "unconfirmed durability stays dirty");
        assert_eq!(
            session.save_count(),
            2,
            "a published save still invalidates older autosave captures"
        );

        registry.sync_dirty_to_marker("bounded-raster-doc").unwrap();
        assert!(
            registry.get("bounded-raster-doc").unwrap().is_dirty(),
            "returning to the old marker cannot clear the pending save"
        );

        registry
            .save("bounded-raster-doc", &files, &target, &SaveStream)
            .expect("the retry confirms the save");
        assert!(
            !registry.get("bounded-raster-doc").unwrap().is_dirty(),
            "a confirmed save clears the pending state"
        );
    }

    #[test]
    fn replace_refuses_dirty_and_swaps_clean_session() {
        let (directory, files, mut registry, source_path) = session_fixture();
        registry.mark_dirty("bounded-raster-doc").unwrap();

        let replacement = load_document_candidate(&files, &source_path).expect("document reloads");
        let error = registry
            .replace(replacement, "Replacement", Some(source_path.clone()))
            .expect_err("a dirty session is not replaced silently");
        assert!(matches!(error, ServiceError::Conflict(_)));
        assert!(registry.get("bounded-raster-doc").unwrap().is_dirty());
        assert_eq!(registry.dirty_sessions().len(), 1);

        let target = directory.path().join("saved.ptz");
        registry
            .save("bounded-raster-doc", &files, &target, &SaveStream)
            .expect("save clears dirty");
        let replacement = load_document_candidate(&files, &source_path).expect("document reloads");
        registry
            .replace(replacement, "Replacement", Some(source_path.clone()))
            .expect("a clean session is replaced");
        let session = registry.get("bounded-raster-doc").unwrap();
        assert_eq!(session.display_name(), "Replacement");
        assert_eq!(session.revision(), 0);
        assert_eq!(session.saved_revision(), 0);
        assert!(!session.is_dirty());
    }

    #[test]
    fn discard_closes_dirty_session() {
        let (_directory, _files, mut registry, _) = session_fixture();
        registry.mark_dirty("bounded-raster-doc").unwrap();
        registry
            .discard("bounded-raster-doc")
            .expect("discard closes session");
        assert!(registry.get("bounded-raster-doc").is_none());
        assert!(registry.dirty_sessions().is_empty());
    }

    #[test]
    fn a_trim_below_the_saved_state_keeps_the_session_dirty() {
        use photrez_core::protocol::Command;

        let (_directory, _files, mut registry, _) = session_fixture();
        let session = registry.get_mut("bounded-raster-doc").unwrap();
        assert!(!session.is_dirty());
        let layer_id = session.loaded_document().content_snapshot().layers[0]
            .id
            .clone();
        let (width, height) = {
            let layer = session
                .loaded_document()
                .document
                .get_layer(&layer_id)
                .expect("layer");
            (layer.width, layer.height)
        };
        for value in [7u8, 9u8] {
            session
                .loaded_document_mut()
                .document
                .write_region(
                    &layer_id,
                    0,
                    0,
                    width as usize,
                    height as usize,
                    vec![value; width as usize * height as usize * 4],
                )
                .expect("pixel write opens one history entry");
        }
        // Leave the cursor on the first entry: the second is redo.
        session
            .loaded_document_mut()
            .document
            .apply_command((Command::Undo, None))
            .expect("undo");
        assert!(session.is_dirty());
        // Dropping the entry under the cursor moves the floor, so the saved
        // base marker can no longer match even though the cursor is 0.
        session
            .loaded_document_mut()
            .document
            .trim_to_byte_budget(0);
        assert!(
            session.is_dirty(),
            "the saved state is no longer reachable, so the tab stays dirty"
        );
    }
}
