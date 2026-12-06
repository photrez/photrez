use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::services::document::LoadedDocument;
use crate::services::error::ServiceError;
use crate::services::file_io::FileIo;
use crate::services::ptz_limits;
use crate::services::save_stream::SaveStream;

static NEXT_SESSION_INSTANCE_ID: AtomicU64 = AtomicU64::new(1);

pub(crate) struct DocumentSession {
    instance_id: u64,
    doc_id: String,
    display_name: String,
    source_path: Option<PathBuf>,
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
}

#[derive(Debug)]
pub(crate) struct SaveReceipt {
    instance_id: u64,
    doc_id: String,
    revision: u64,
}

impl DocumentSession {
    fn new(
        loaded: LoadedDocument,
        display_name: String,
        source_path: Option<PathBuf>,
    ) -> Result<Self, ServiceError> {
        let instance_id = NEXT_SESSION_INSTANCE_ID
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |id| id.checked_add(1))
            .map_err(|_| ServiceError::Internal("Document session ID overflow".into()))?;
        let has_file_baseline = source_path.is_some();
        let mut session = Self {
            instance_id,
            doc_id: loaded.document_id().to_owned(),
            display_name,
            source_path,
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
            Some(saved) => self.current_marker() != Some(saved),
            None => self.revision != self.saved_revision,
        }
    }

    fn current_marker(&self) -> Option<HistoryMarker> {
        self.loaded
            .registry
            .history_query(&self.doc_id)
            .map(|query| HistoryMarker {
                cursor: query.cursor,
                tip_seq: query
                    .cursor
                    .checked_sub(1)
                    .and_then(|index| query.entries.get(index as usize))
                    .map(|entry| entry.seq),
            })
    }

    /// A history step that lands back on the saved marker is clean; every
    /// other step counts as an edit.
    fn sync_dirty_to_marker(&mut self) -> Result<(), ServiceError> {
        if let Some(saved) = self.saved_marker
            && self.current_marker() == Some(saved)
        {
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
    ) -> Result<SaveReceipt, ServiceError> {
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
                return Err(ServiceError::Published(message));
            }
            Err(ServiceError::PublishedUnconfirmed(message)) => {
                // Published somewhere through the bound handle, but the
                // old saved marker must not make this session read clean:
                // stay dirty until a confirmed save lands, and keep the
                // old source path (the destination was not adopted).
                self.dirty_override = true;
                return Err(ServiceError::PublishedUnconfirmed(message));
            }
            Err(error) => return Err(error),
        }
        self.source_path = Some(path.to_path_buf());
        self.saved_revision = revision;
        let marker = self.current_marker();
        self.saved_marker = marker;
        self.dirty_override = false;
        Ok(SaveReceipt {
            instance_id: self.instance_id,
            doc_id: self.doc_id.clone(),
            revision,
        })
    }

    fn close_after_save(&mut self, receipt: &SaveReceipt) -> Result<(), ServiceError> {
        self.ensure_open()?;
        if receipt.instance_id != self.instance_id
            || receipt.doc_id != self.doc_id
            || receipt.revision != self.revision
            || receipt.revision != self.saved_revision
            || self.is_dirty()
        {
            return Err(ServiceError::Conflict(
                "Save receipt does not match the current document revision".into(),
            ));
        }
        self.closed = true;
        Ok(())
    }

    fn discard(&mut self) -> Result<(), ServiceError> {
        self.ensure_open()?;
        self.closed = true;
        Ok(())
    }

    fn cancel(&self) -> Result<(), ServiceError> {
        self.ensure_open()
    }
}

#[derive(Default)]
pub(crate) struct SessionRegistry {
    sessions: HashMap<String, DocumentSession>,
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
        if self.sessions.contains_key(&doc_id) {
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
    ) -> Result<SaveReceipt, ServiceError> {
        self.sessions
            .get_mut(doc_id)
            .ok_or_else(|| ServiceError::Conflict("Document session is not open".into()))?
            .save(files, path, save_stream)
    }

    pub(crate) fn close_after_save(
        &mut self,
        doc_id: &str,
        receipt: &SaveReceipt,
    ) -> Result<(), ServiceError> {
        let session = self
            .sessions
            .get_mut(doc_id)
            .ok_or_else(|| ServiceError::Conflict("Document session is not open".into()))?;
        session.close_after_save(receipt)?;
        self.sessions.remove(doc_id);
        Ok(())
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

    pub(crate) fn cancel(&self, doc_id: &str) -> Result<(), ServiceError> {
        self.sessions
            .get(doc_id)
            .ok_or_else(|| ServiceError::Conflict("Document session is not open".into()))?
            .cancel()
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
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

    use crate::services::document::load_document_candidate;
    use crate::services::error::ServiceError;
    use crate::services::file_io::{FileIo, LocalFileIo};
    use crate::services::save_stream::SaveStream;
    use crate::services::session::SessionRegistry;

    static NEXT_TEMP_DIRECTORY: AtomicU64 = AtomicU64::new(0);
    const FIXTURE: &[u8] = include_bytes!("../../tests/fixtures/bounded-raster.ptz");

    struct TestDirectory(PathBuf);

    impl TestDirectory {
        fn new() -> Self {
            for _ in 0..32 {
                let id = NEXT_TEMP_DIRECTORY.fetch_add(1, Ordering::Relaxed);
                let path = std::env::temp_dir()
                    .join(format!("photrez-session-{}-{id}", std::process::id()));
                match fs::create_dir(&path) {
                    // Hand the file boundary the link-free spelling of the
                    // scratch root.
                    Ok(()) => return Self(fs::canonicalize(&path).unwrap_or(path)),
                    Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                    Err(error) => panic!("create test directory: {error}"),
                }
            }
            panic!("could not allocate a unique test directory");
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TestDirectory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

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
        let receipt = registry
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
        registry
            .close_after_save("bounded-raster-doc", &receipt)
            .expect("matching receipt closes session");
        assert!(registry.get("bounded-raster-doc").is_none());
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
        // RED before fix: a confirmed publication with a failed flush
        // returned Published and the session kept the old source path, so
        // the next save targeted the wrong file. GREEN: the new path is
        // adopted, the session stays dirty even if history returns to the
        // old saved marker, and only a confirmed save clears it.
        let (directory, files, mut registry, _source) = session_fixture();
        let earlier_receipt = registry
            .save(
                "bounded-raster-doc",
                &files,
                &directory.path().join("first.ptz"),
                &SaveStream,
            )
            .expect("the first save confirms");
        crate::services::save_stream::fail_next_parent_sync();
        let target = directory.path().join("saveas.ptz");
        let error = registry
            .save("bounded-raster-doc", &files, &target, &SaveStream)
            .expect_err("the injected flush failure is reported");
        assert!(matches!(error, ServiceError::Published(_)), "{error}");

        let session = registry.get("bounded-raster-doc").unwrap();
        assert_eq!(session.source_path(), Some(target.as_path()));
        assert!(session.is_dirty(), "unconfirmed durability stays dirty");

        // RED before fix: the earlier receipt still matched identity and
        // revision, so it closed the dirty session without a confirmed
        // save of the new destination.
        assert!(
            registry
                .close_after_save("bounded-raster-doc", &earlier_receipt)
                .is_err(),
            "an earlier receipt cannot close a session with a pending warning"
        );
        assert!(
            registry.get("bounded-raster-doc").is_some(),
            "the refused close keeps the session open"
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
    fn stale_receipt_after_edit_and_cancel_does_not_close() {
        let (directory, files, mut registry, _) = session_fixture();
        let target = directory.path().join("saved.ptz");
        let receipt = registry
            .save("bounded-raster-doc", &files, &target, &SaveStream)
            .expect("save completes");
        registry.mark_dirty("bounded-raster-doc").unwrap();

        assert!(
            registry
                .close_after_save("bounded-raster-doc", &receipt)
                .is_err()
        );
        registry
            .cancel("bounded-raster-doc")
            .expect("cancel keeps session open");
        let session = registry.get("bounded-raster-doc").unwrap();
        assert!(session.is_dirty());
        assert!(!session.is_closed());
        assert!(
            registry
                .close_after_save("bounded-raster-doc", &receipt)
                .is_err()
        );
        assert!(registry.get("bounded-raster-doc").is_some());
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
    fn discard_closes_while_cancel_keeps_dirty_session_open() {
        let (_directory, _files, mut registry, _) = session_fixture();
        registry.mark_dirty("bounded-raster-doc").unwrap();
        registry
            .cancel("bounded-raster-doc")
            .expect("cancel is non-destructive");
        assert!(registry.get("bounded-raster-doc").unwrap().is_dirty());
        registry
            .discard("bounded-raster-doc")
            .expect("discard closes session");
        assert!(registry.get("bounded-raster-doc").is_none());
        assert!(registry.dirty_sessions().is_empty());
    }

    #[test]
    fn receipt_cannot_close_reopened_session_with_same_document_id() {
        let (directory, files, mut registry, source_path) = session_fixture();
        let target = directory.path().join("saved.ptz");
        let receipt = registry
            .save("bounded-raster-doc", &files, &target, &SaveStream)
            .expect("save completes");
        registry
            .discard("bounded-raster-doc")
            .expect("first session closes");

        let replacement = load_document_candidate(&files, &source_path).expect("document reloads");
        registry
            .open(replacement, "Fixture", Some(source_path))
            .expect("replacement session opens");
        assert!(
            registry
                .close_after_save("bounded-raster-doc", &receipt)
                .is_err()
        );
        assert!(!registry.get("bounded-raster-doc").unwrap().is_closed());
    }
}
