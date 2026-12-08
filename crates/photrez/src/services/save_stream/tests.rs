use super::*;
use crate::services::error::ServiceError;
use crate::services::file_io::{FileIo, LocalFileIo};
use photrez_core::pixel::export::encode_image;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_TEST_DIR: AtomicU64 = AtomicU64::new(1);

struct TestDir(PathBuf);

impl TestDir {
    fn new(label: &str) -> Self {
        let id = NEXT_TEST_DIR.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "photrez-save-stream-{label}-{}-{id}",
            std::process::id()
        ));
        fs::create_dir_all(&path).expect("test directory is created");
        // The file boundary rejects a symbolic link anywhere in a path, and a
        // temp root can sit behind one, so it gets the link-free spelling.
        Self(fs::canonicalize(&path).unwrap_or(path))
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Windows keeps a directory alive while the retained capability handle is
/// open, so removal fails with a sharing violation or an access denial. Any
/// other error means the fixture is broken and must fail the test.
fn retained_handle_keeps_dir(error: &std::io::Error) -> bool {
    cfg!(windows) && matches!(error.raw_os_error(), Some(5) | Some(32))
}

/// Windows needs a privilege for directory symlinks; without it the redirect
/// cannot be staged. `ERROR_PRIVILEGE_NOT_HELD` (1314) is the only skip. Any
/// other creation error is a fixture failure.
fn host_lacks_dir_symlink(error: &std::io::Error) -> bool {
    cfg!(windows) && error.raw_os_error() == Some(1314)
}

fn target(directory: &Path, name: &str) -> SaveTarget {
    LocalFileIo::new(directory, directory.join("approvals.json"))
        .expect("save target authorizer opens")
        .authorize_save_target(&directory.join(name))
        .expect("cache target is authorized")
}

fn png() -> Vec<u8> {
    encode_image(1, 1, &[255, 0, 0, 255], "png", 100).expect("1x1 PNG encodes")
}

// Captured from an external canvas renderer: a 1x1 bitmap drawn through its
// own canvas and encoded as an "image/png" blob.
const REFERENCE_CANVAS_PNG: [u8; 88] = [
    137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1, 8, 6, 0,
    0, 0, 31, 21, 196, 137, 0, 0, 0, 13, 73, 68, 65, 84, 120, 1, 98, 58, 81, 161, 241, 31, 0, 0, 0,
    255, 255, 195, 173, 177, 143, 0, 0, 0, 6, 73, 68, 65, 84, 3, 0, 5, 230, 2, 106, 179, 130, 221,
    138, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
];

fn assert_code(error: ServiceError, expected: &str) {
    assert_eq!(error.code(), expected, "{error}");
}

fn read_entry(archive: &mut zip::ZipArchive<File>, name: &str) -> Vec<u8> {
    let mut entry = archive
        .by_name(name)
        .expect("expected archive entry exists");
    let mut bytes = Vec::new();
    entry.read_to_end(&mut bytes).expect("entry can be read");
    bytes
}

fn fail_next_finalize_sync(handle: SaveHandle) {
    registry()
        .sessions
        .get_mut(&handle)
        .expect("save session exists")
        .fail_finalize_sync = true;
}

#[test]
fn approved_target_roundtrips_document_and_layer_bytes() {
    let directory = TestDir::new("roundtrip");
    let final_path = directory.path().join("roundtrip.ptz");
    let document = br#"{"format":1}"#;
    let layer = png();
    let stream = SaveStream;
    let handle = stream
        .begin(target(directory.path(), "roundtrip.ptz"), document)
        .expect("approved target starts");
    stream
        .write_layer(handle, "paint", &layer)
        .expect("layer is written");
    stream.end(handle).expect("archive commits");

    let mut archive = zip::ZipArchive::new(File::open(final_path).expect("target exists"))
        .expect("target is a ZIP archive");
    assert_eq!(archive.len(), 2);
    assert_eq!(read_entry(&mut archive, "document.json"), document);
    assert_eq!(read_entry(&mut archive, "layers/paint.png"), layer);
}

#[test]
fn reference_png_bytes_roundtrip_exactly_and_decode_to_one_pixel() {
    let directory = TestDir::new("reference-png");
    let final_path = directory.path().join("reference-png.ptz");
    let stream = SaveStream;
    let handle = stream
        .begin(target(directory.path(), "reference-png.ptz"), b"{}")
        .expect("save starts");
    stream
        .write_layer(handle, "reference", &REFERENCE_CANVAS_PNG)
        .expect("reference PNG writes");
    stream.end(handle).expect("archive commits");

    let mut archive = zip::ZipArchive::new(File::open(final_path).expect("target exists"))
        .expect("target is a ZIP archive");
    let saved_png = read_entry(&mut archive, "layers/reference.png");
    assert_eq!(saved_png, REFERENCE_CANVAS_PNG);

    let mut rgba = [0_u8; 4];
    let dimensions = photrez_core::pixel::export::decode_png_into(&saved_png, &mut rgba)
        .expect("saved reference PNG decodes");
    assert_eq!((dimensions.width(), dimensions.height()), (1, 1));
    assert_eq!(
        rgba.len(),
        dimensions.width() as usize * dimensions.height() as usize * 4
    );
}

#[test]
fn invalid_layer_id_is_rejected_before_zip_mutation() {
    let directory = TestDir::new("invalid-id");
    let final_path = directory.path().join("invalid-id.ptz");
    let stream = SaveStream;
    let handle = stream
        .begin(target(directory.path(), "invalid-id.ptz"), b"{}")
        .expect("save starts");
    assert_code(
        stream
            .write_layer(handle, "../escape", &png())
            .expect_err("invalid layer ID is rejected"),
        "E_VALIDATION",
    );
    stream
        .write_layer(handle, "valid", &png())
        .expect("session remains usable after validation failure");
    stream.end(handle).expect("archive commits");

    let mut archive = zip::ZipArchive::new(File::open(final_path).expect("target exists"))
        .expect("target is a ZIP archive");
    assert_eq!(archive.len(), 2);
    assert_eq!(read_entry(&mut archive, "layers/valid.png"), png());
}

#[test]
fn duplicate_layer_id_is_rejected_before_zip_mutation() {
    let directory = TestDir::new("duplicate-id");
    let final_path = directory.path().join("duplicate-id.ptz");
    let layer = png();
    let stream = SaveStream;
    let handle = stream
        .begin(target(directory.path(), "duplicate-id.ptz"), b"{}")
        .expect("save starts");
    stream
        .write_layer(handle, "same", &layer)
        .expect("first layer is written");
    assert_code(
        stream
            .write_layer(handle, "same", &layer)
            .expect_err("duplicate layer ID is rejected"),
        "E_VALIDATION",
    );
    stream.end(handle).expect("archive commits");

    let mut archive = zip::ZipArchive::new(File::open(final_path).expect("target exists"))
        .expect("target is a ZIP archive");
    assert_eq!(archive.len(), 2);
    assert_eq!(read_entry(&mut archive, "layers/same.png"), layer);
}

#[test]
fn same_path_conflicts_and_path_lock_releases_after_cancel_and_end() {
    let directory = TestDir::new("path-lock");
    let final_path = directory.path().join("path-lock.ptz");
    let stream = SaveStream;
    let first = stream
        .begin(target(directory.path(), "path-lock.ptz"), b"{}")
        .expect("first save starts");
    assert_code(
        stream
            .begin(target(directory.path(), "path-lock.ptz"), b"{}")
            .expect_err("same final path cannot have two active sessions"),
        "E_CONFLICT",
    );
    stream.cancel(first).expect("first save cancels");

    let second = stream
        .begin(target(directory.path(), "path-lock.ptz"), b"{}")
        .expect("cancel releases path lock");
    stream.end(second).expect("second save commits");
    fs::remove_file(&final_path).expect("committed target is removed for lock check");
    let third = stream
        .begin(target(directory.path(), "path-lock.ptz"), b"{}")
        .expect("end releases path lock");
    stream.end(third).expect("third save commits");
}

#[test]
fn same_name_follows_the_volume_case_rule() {
    let draft = Path::new("Draft.ptz");
    let lower = Path::new("draft.ptz");
    assert!(
        same_name(draft, lower, true),
        "one entry on a case-insensitive volume"
    );
    assert!(
        !same_name(draft, lower, false),
        "two entries on a case-sensitive volume"
    );
    assert!(!same_name(draft, Path::new("Other.ptz"), true));
    // Case folding is not ASCII-only: É and é are one entry too.
    assert!(same_name(Path::new("É.ptz"), Path::new("é.ptz"), true));
    assert!(!same_name(Path::new("É.ptz"), Path::new("é.ptz"), false));
    assert!(same_path(Path::new("a/É.ptz"), Path::new("A/é.ptz"), true));
    assert!(!same_path(
        Path::new("a/É.ptz"),
        Path::new("A/é.ptz"),
        false
    ));
}

#[test]
fn case_variant_reservations_conflict_only_on_case_insensitive_volumes() {
    let directory = TestDir::new("case-variant");
    let dir = Dir::open_ambient_dir(directory.path(), cap_std::ambient_authority())
        .expect("test directory opens");
    let upper = Reservation::new(
        &dir,
        Path::new("Draft.ptz"),
        &directory.path().join("Draft.ptz"),
    );
    let lower = Reservation::new(
        &dir,
        Path::new("draft.ptz"),
        &directory.path().join("draft.ptz"),
    );
    // The filesystem is the ground truth for this volume.
    dir.write("CaseProbe", b"").expect("probe writes");
    let volume_ignores_case = dir.metadata("caseprobe").is_ok();
    let _ = dir.remove_file("CaseProbe");
    assert_eq!(
        upper.conflicts_with(&lower),
        volume_ignores_case,
        "two spellings of one entry conflict exactly when the volume ignores case"
    );
}

#[test]
fn releasing_one_reservation_keeps_a_second_session_on_the_same_target() {
    let directory = TestDir::new("release-identity");
    let dir = Dir::open_ambient_dir(directory.path(), cap_std::ambient_authority())
        .expect("test directory opens");
    let path = directory.path().join("Draft.ptz");
    let first = Reservation::new(&dir, Path::new("Draft.ptz"), &path);
    let mut second = Reservation::new(&dir, Path::new("Draft.ptz"), &path);
    // Inconsistent probe answers are what make target matching ambiguous.
    second.case_insensitive = !first.case_insensitive;
    let mut registry = Registry::default();
    registry.active_targets.push(first.clone());
    registry.active_targets.push(second.clone());
    release_reservation_from_registry(&mut registry, &second);
    assert_eq!(registry.active_targets.len(), 1);
    assert_eq!(
        registry.active_targets[0].id, first.id,
        "the other session keeps its reservation"
    );
}

#[test]
fn metadata_limit_rejects_before_creating_final_or_temporary_file() {
    let directory = TestDir::new("metadata-limit");
    let final_path = directory.path().join("metadata-limit.ptz");
    let document = vec![b'x'; crate::services::ptz_limits::MAX_DOCUMENT_JSON_BYTES as usize + 1];
    assert_code(
        SaveStream
            .begin(target(directory.path(), "metadata-limit.ptz"), &document)
            .expect_err("oversized document metadata is rejected"),
        "E_RESOURCE_LIMIT",
    );
    assert!(!final_path.exists());
    assert_eq!(
        fs::read_dir(directory.path())
            .expect("directory reads")
            .count(),
        0
    );
}

#[test]
fn layer_resource_limit_rejection_leaves_final_absent() {
    let directory = TestDir::new("layer-limit");
    let final_path = directory.path().join("layer-limit.ptz");
    let stream = SaveStream;
    let handle = stream
        .begin(target(directory.path(), "layer-limit.ptz"), b"{}")
        .expect("save starts");
    // Reserve the encoded budget without allocating or writing a GiB-sized buffer.
    super::registry()
        .sessions
        .get_mut(&handle)
        .expect("active session exists")
        .budget
        .reserve_layer(
            "reserved",
            1,
            1,
            crate::services::ptz_limits::MAX_ARCHIVE_ENTRY_BYTES - 2,
        )
        .expect("two-byte document plus reservation fills the encoded budget");
    assert_code(
        stream
            .write_layer(handle, "large", &png())
            .expect_err("encoded PNG exceeds the remaining archive budget"),
        "E_RESOURCE_LIMIT",
    );
    stream.cancel(handle).expect("rejected save cancels");
    assert!(!final_path.exists());
}

#[test]
fn cancel_removes_temporary_file_and_leaves_final_untouched() {
    let directory = TestDir::new("cancel");
    let final_path = directory.path().join("cancel.ptz");
    let stream = SaveStream;
    let handle = stream
        .begin(target(directory.path(), "cancel.ptz"), b"{}")
        .expect("save starts");
    assert!(!final_path.exists());
    assert_eq!(
        fs::read_dir(directory.path())
            .expect("directory reads")
            .count(),
        1
    );
    stream.cancel(handle).expect("save cancels");
    assert!(!final_path.exists());
    assert_eq!(
        fs::read_dir(directory.path())
            .expect("directory reads")
            .count(),
        0
    );
}

#[test]
fn end_atomically_commits_only_after_archive_is_finished() {
    let directory = TestDir::new("atomic-end");
    let final_path = directory.path().join("atomic-end.ptz");
    let stream = SaveStream;
    let handle = stream
        .begin(target(directory.path(), "atomic-end.ptz"), b"{}")
        .expect("save starts");
    assert!(!final_path.exists());
    stream.end(handle).expect("archive commits");
    assert!(final_path.exists());
    assert_eq!(
        fs::read_dir(directory.path())
            .expect("directory reads")
            .count(),
        1
    );
    let archive = zip::ZipArchive::new(File::open(final_path).expect("target exists"))
        .expect("committed target is a ZIP archive");
    assert_eq!(archive.len(), 1);
}

/// RED: the durability step reopened the parent by pathname after publication,
/// so it failed once the bound directory moved. GREEN: the flush uses the
/// retained handle, so the save still publishes inside the moved directory.
#[cfg(unix)]
#[test]
fn durability_flush_follows_the_bound_directory_not_the_pathname() {
    struct MoveBack {
        from: PathBuf,
        to: PathBuf,
    }

    impl Drop for MoveBack {
        fn drop(&mut self) {
            let _ = fs::rename(&self.from, &self.to);
        }
    }

    let directory = TestDir::new("bound-durability");
    let moved = directory.path().with_file_name(format!(
        "{}-moved",
        directory
            .path()
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("bound")
    ));
    let stream = SaveStream;
    let handle = stream
        .begin(target(directory.path(), "bound.ptz"), b"{}")
        .expect("save starts");

    fs::rename(directory.path(), &moved).expect("bound directory moves");
    let renamed = MoveBack {
        from: moved.clone(),
        to: directory.path().to_path_buf(),
    };

    // RED before fix: the reservation held only the old pathname, so this
    // second save would start and both sessions could commit to one file.
    // GREEN: the reservation keys on the bound directory identity, so the
    // second pathname cannot start a competing session.
    let conflict = stream
        .begin(target(&moved, "bound.ptz"), b"{}")
        .expect_err("the moved directory is still reserved");
    assert!(matches!(conflict, ServiceError::Conflict(_)), "{conflict}");

    // The retained handle still publishes into the moved directory and the
    // flush follows it, but the reported pathname no longer names the file,
    // so the outcome is the distinct Published error, never a clean receipt
    // for the old path.
    let error = stream
        .end(handle)
        .expect_err("a moved destination cannot be reported at the old path");
    assert!(
        matches!(error, ServiceError::PublishedUnconfirmed(_)),
        "{error}"
    );
    assert!(
        !error.to_string().contains("durability also failed"),
        "the retained handle must flush cleanly: {error}"
    );
    assert_eq!(error.code(), "E_PUBLISHED_UNCONFIRMED");
    assert!(
        moved.join("bound.ptz").is_file(),
        "the archive lands in the directory the handle owns"
    );
    let _ = stream.cancel(handle);
    drop(renamed);
}

/// RED: release matched only the pathname, so ending a session bound to a moved
/// directory also dropped the newer session's reservation for that pathname.
/// GREEN: release matches the bound directory identity.
#[cfg(unix)]
#[test]
fn ending_a_moved_session_keeps_the_new_pathname_reserved() {
    let base = TestDir::new("reservation-identity");
    let bound = base.path().join("bound");
    fs::create_dir(&bound).expect("bound directory");
    let stream = SaveStream;
    let stale = stream
        .begin(target(&bound, "doc.ptz"), b"{}")
        .expect("save starts");
    fs::rename(&bound, base.path().join("moved")).expect("bound moves");
    fs::create_dir(&bound).expect("old pathname is re-created");
    let fresh = stream
        .begin(target(&bound, "doc.ptz"), b"{}")
        .expect("a new directory identity is free");

    stream.cancel(stale).expect("the moved session cancels");
    let conflict = stream
        .begin(target(&bound, "doc.ptz"), b"{}")
        .expect_err("the newer session still holds the pathname");
    assert!(matches!(conflict, ServiceError::Conflict(_)), "{conflict}");
    stream.cancel(fresh).expect("cleanup");
}

#[test]
fn failed_directory_sync_reports_post_publication_failure() {
    // RED before fix: the no-replace path returned after the hard link without
    // flushing the directory, so a crash could drop the published entry.
    // GREEN: the sync runs after publication, and its failure names a
    // published file instead of a write that never happened.
    let directory = TestDir::new("parent-sync");
    let final_path = directory.path().join("synced.ptz");
    FAIL_PARENT_SYNC.with(|flag| flag.set(true));

    let error = write_file_atomic_path(&final_path, b"published bytes", true)
        .expect_err("injected directory sync fails");

    assert!(matches!(error, ServiceError::Published(_)), "{error}");
    assert_eq!(error.code(), "E_PUBLISHED");
    assert_eq!(
        fs::read(&final_path).expect("published bytes remain"),
        b"published bytes"
    );
}

/// A directory that grants write and search but not read cannot be reopened
/// for a directory flush. The export must still publish, but the skipped
/// flush is reported as `Published`, never as a completed save. RED before
/// fix: the export returned an error and discarded the completed temp, so a
/// save that worked before the durability change failed; then the opposite
/// fix discarded the reopen error and reported silent success.
#[cfg(unix)]
#[test]
fn export_publishes_when_the_durability_handle_is_unavailable() {
    let directory = TestDir::new("export-durability");
    let final_path = directory.path().join("export.png");
    FAIL_DURABILITY_HANDLE.with(|flag| flag.set(true));

    let error = write_file_atomic_path(&final_path, b"image bytes", true)
        .expect_err("a skipped flush is reported, not hidden");
    assert!(matches!(error, ServiceError::Published(_)), "{error}");
    assert_eq!(error.code(), "E_PUBLISHED");

    assert_eq!(
        fs::read(&final_path).expect("published bytes remain"),
        b"image bytes"
    );
    assert_eq!(
        fs::read_dir(directory.path())
            .expect("directory reads")
            .count(),
        1,
        "only the published file remains"
    );
}

/// RED before fix: the retained handle published into the moved directory
/// while the caller was told the file landed at the old pathname, which no
/// longer named it. GREEN: publication stays bound to the directory handle
/// and the outcome is a distinct post-publication error naming the stale
/// report path; the bytes remain at the moved location.
#[cfg(unix)]
#[test]
fn save_reports_published_when_the_destination_directory_moves() {
    let directory = TestDir::new("moved-report");
    let holder = TestDir::new("moved-holder");
    let reported = directory.path().join("doc.ptz");
    let stream = SaveStream;
    let handle = stream
        .begin(target(directory.path(), "doc.ptz"), br#"{"moved":true}"#)
        .expect("session begins");
    stream
        .write_layer(handle, "paint", &png())
        .expect("layer writes");

    let moved = holder.path().join("moved-in");
    fs::rename(directory.path(), &moved).expect("destination directory moves");

    let error = stream
        .end(handle)
        .expect_err("a moved destination cannot be reported at the old path");
    assert!(
        matches!(error, ServiceError::PublishedUnconfirmed(_)),
        "{error}"
    );
    assert!(
        !error.to_string().contains("durability also failed"),
        "the retained handle must flush cleanly: {error}"
    );
    assert_eq!(error.code(), "E_PUBLISHED_UNCONFIRMED");
    assert!(
        moved.join("doc.ptz").exists(),
        "the file lands in the moved directory through the retained handle"
    );
    assert!(!reported.exists(), "nothing lands at the stale pathname");
    let _ = stream.cancel(handle);
    let _ = fs::remove_dir_all(&moved);
}

#[test]
fn existing_target_is_replaced_only_at_successful_finalize() {
    let directory = TestDir::new("replace-existing");
    let final_path = directory.path().join("existing.ptz");
    let original = b"previous committed bytes";
    fs::write(&final_path, original).expect("existing target is created");
    let document = br#"{"replacement":true}"#;
    let stream = SaveStream;
    let handle = stream
        .begin(target(directory.path(), "existing.ptz"), document)
        .expect("existing approved regular target starts");
    assert_eq!(
        fs::read(&final_path).expect("old target remains readable"),
        original
    );
    stream
        .write_layer(handle, "paint", &png())
        .expect("replacement layer writes");
    assert_eq!(
        fs::read(&final_path).expect("old target remains readable"),
        original
    );
    stream.end(handle).expect("replacement commits");

    let mut archive = zip::ZipArchive::new(File::open(final_path).expect("new target exists"))
        .expect("new target is a ZIP archive");
    assert_eq!(read_entry(&mut archive, "document.json"), document);
}

#[test]
fn cancel_preserves_existing_target_bytes() {
    let directory = TestDir::new("cancel-existing");
    let final_path = directory.path().join("existing.ptz");
    let original = b"existing target stays unchanged";
    fs::write(&final_path, original).expect("existing target is created");
    let stream = SaveStream;
    let handle = stream
        .begin(target(directory.path(), "existing.ptz"), b"{}")
        .expect("existing target starts");
    assert_eq!(
        fs::read(&final_path).expect("target remains readable"),
        original
    );
    stream.cancel(handle).expect("save cancels");
    assert_eq!(
        fs::read(&final_path).expect("target remains readable"),
        original
    );
}

#[test]
fn finalize_failure_retains_handle_for_cancel() {
    let directory = TestDir::new("finalize-failure");
    let final_path = directory.path().join("failure.ptz");
    let stream = SaveStream;
    let handle = stream
        .begin(target(directory.path(), "failure.ptz"), b"{}")
        .expect("save starts");
    fail_next_finalize_sync(handle);
    assert_code(
        stream
            .end(handle)
            .expect_err("injected sync failure is returned"),
        "E_IO",
    );
    assert!(!final_path.exists());
    assert_code(
        stream
            .begin(target(directory.path(), "failure.ptz"), b"{}")
            .expect_err("path remains locked while cleanup is pending"),
        "E_CONFLICT",
    );
    stream
        .cancel(handle)
        .expect("retained handle cancels cleanup-only session");
    assert!(!final_path.exists());
    let next = stream
        .begin(target(directory.path(), "failure.ptz"), b"{}")
        .expect("cancel releases path lock");
    stream.cancel(next).expect("new session cancels");
}

/// The lock exists to serialize one save per destination, not to keep a
/// canceled session alive after cleanup fails. A failed cleanup is reported,
/// but the reservation is released so the next save can proceed.
#[test]
fn cancel_releases_the_path_lock_when_temp_cleanup_fails() {
    let directory = TestDir::new("cleanup-retry");
    let final_path = directory.path().join("retry.ptz");
    let stream = SaveStream;
    let handle = stream
        .begin(target(directory.path(), "retry.ptz"), b"{}")
        .expect("save starts");
    fail_next_temp_removal(handle);
    assert_code(
        stream
            .cancel(handle)
            .expect_err("injected temp removal error is returned"),
        "E_IO",
    );
    assert!(!final_path.exists());
    let next = stream
        .begin(target(directory.path(), "retry.ptz"), b"{}")
        .expect("failed cleanup does not keep the path locked");
    stream.cancel(next).expect("new session cancels");
}

#[test]
fn symlink_substitution_is_rejected_without_touching_its_target() {
    let directory = TestDir::new("symlink-substitution");
    let final_path = directory.path().join("target.ptz");
    let victim_path = directory.path().join("victim.ptz");
    let victim_bytes = b"symlink target bytes";
    fs::write(&victim_path, victim_bytes).expect("victim file is created");
    let stream = SaveStream;
    let handle = stream
        .begin(target(directory.path(), "target.ptz"), b"{}")
        .expect("save starts before substitution");

    #[cfg(windows)]
    let link_result = std::os::windows::fs::symlink_file(&victim_path, &final_path);
    #[cfg(unix)]
    let link_result = std::os::unix::fs::symlink(&victim_path, &final_path);
    #[cfg(not(any(windows, unix)))]
    let link_result: std::io::Result<()> = Err(std::io::Error::other(
        "symlink unsupported on this platform",
    ));
    if let Err(error) = link_result {
        eprintln!("SKIP symlink substitution: host could not create a file symlink: {error}");
        stream
            .cancel(handle)
            .expect("save cancels after symlink skip");
        return;
    }

    assert_code(
        stream
            .end(handle)
            .expect_err("final target symlink substitution is rejected"),
        "E_VALIDATION",
    );
    assert!(
        fs::symlink_metadata(&final_path)
            .expect("substitution remains a symlink")
            .file_type()
            .is_symlink()
    );
    assert_eq!(
        fs::read(&victim_path).expect("victim remains readable"),
        victim_bytes
    );
    stream
        .cancel(handle)
        .expect("failed finalize session remains cancellable");
}

#[test]
fn dir_scoped_publish_commits_both_modes_without_leaving_a_temp_file() {
    let directory = TestDir::new("dir-scoped");
    let document = br#"{"format":1}"#;
    let layer = png();
    let stream = SaveStream;

    let replace_path = directory.path().join("replace.ptz");
    let handle = stream
        .begin(target(directory.path(), "replace.ptz"), document)
        .expect("replace save starts");
    stream
        .write_layer(handle, "paint", &layer)
        .expect("layer writes");
    stream.end(handle).expect("replace commits");
    let mut archive = zip::ZipArchive::new(File::open(&replace_path).expect("replace exists"))
        .expect("replace is a ZIP archive");
    assert_eq!(read_entry(&mut archive, "document.json"), document);
    assert_eq!(read_entry(&mut archive, "layers/paint.png"), layer);
    drop(archive);

    let new_path = directory.path().join("new.ptz");
    let handle = stream
        .begin_no_replace(target(directory.path(), "new.ptz"), document)
        .expect("no-replace save starts");
    stream
        .write_layer(handle, "paint", &layer)
        .expect("layer writes");
    stream.end(handle).expect("no-replace commits");
    let mut archive = zip::ZipArchive::new(File::open(&new_path).expect("new target exists"))
        .expect("new target is a ZIP archive");
    assert_eq!(read_entry(&mut archive, "document.json"), document);
    drop(archive);

    let entries: Vec<_> = fs::read_dir(directory.path())
        .expect("directory reads")
        .map(|entry| entry.expect("entry reads").path())
        .collect();
    assert_eq!(entries.len(), 2, "no temporary file remains");
    assert!(entries.contains(&replace_path));
    assert!(entries.contains(&new_path));
}

/// RED proof: with the old temp creation, a parent replaced by a symlink after
/// authorization redirected the temp file and the publish outside the write
/// root. cap-std's `open_dir` refuses to resolve that link beneath the anchor.
#[test]
fn a_parent_swapped_for_a_symlink_cannot_redirect_the_write() {
    let root = TestDir::new("parent-swap-root");
    let outside = TestDir::new("parent-swap-outside");
    let sub = root.path().join("sub");
    fs::create_dir(&sub).expect("subdirectory is created");
    let authorized = LocalFileIo::new(root.path(), root.path().join("approvals.json"))
        .expect("authorizer opens")
        .authorize_save_target(&sub.join("out.ptz"))
        .expect("target is authorized before the swap");

    if let Err(error) = fs::remove_dir(&sub) {
        if retained_handle_keeps_dir(&error) {
            eprintln!("SKIP parent removal: the retained handle keeps it alive");
            return;
        }
        panic!("parent removal failed unexpectedly: {error}");
    }
    let linked = {
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(outside.path(), &sub)
        }
        #[cfg(windows)]
        {
            std::os::windows::fs::symlink_dir(outside.path(), &sub)
        }
        #[cfg(not(any(unix, windows)))]
        {
            Ok(())
        }
    };
    if let Err(error) = linked {
        if host_lacks_dir_symlink(&error) {
            eprintln!("SKIP parent symlink: host cannot create a directory symlink");
            return;
        }
        panic!("parent symlink failed unexpectedly: {error}");
    }

    let result = SaveStream.begin(authorized, br#"{"format":1}"#);
    assert!(result.is_err(), "the swapped parent must refuse the write");
    assert!(
        !outside.path().join("out.ptz").exists(),
        "nothing lands in the linked directory"
    );
    let entries: Vec<_> = fs::read_dir(outside.path())
        .expect("outside directory reads")
        .collect();
    assert!(
        entries.is_empty(),
        "no temporary file lands outside the root"
    );
}

/// RED proof: with an ambient open of the whole parent path, replacing an
/// ANCESTOR after authorization redirected the write outside the root. The
/// capability stored on the SaveTarget resolves every component beneath the
/// authorized root handle and refuses the swapped link.
#[test]
fn an_ancestor_swapped_for_a_symlink_cannot_redirect_the_write() {
    use crate::services::file_io::RootFileIo;

    let root = TestDir::new("ancestor-swap-root");
    let outside = TestDir::new("ancestor-swap-outside");
    // Mirror the missing subtree so an ambient open of the swapped ancestor
    // would find a writable destination instead of failing on a missing "b".
    fs::create_dir(outside.path().join("b")).expect("mirror directory is created");
    let ancestor = root.path().join("a");
    fs::create_dir_all(ancestor.join("b")).expect("nested directory is created");
    let authorized = RootFileIo::new(&[], std::slice::from_ref(&root.path().to_path_buf()))
        .expect("root authorizer opens")
        .authorize_save_target(&ancestor.join("b/out.ptz"))
        .expect("target is authorized before the swap");

    if let Err(error) = fs::remove_dir_all(&ancestor) {
        if retained_handle_keeps_dir(&error) {
            eprintln!("SKIP ancestor removal: the retained handle keeps it alive");
            return;
        }
        panic!("ancestor removal failed unexpectedly: {error}");
    }
    let linked = {
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(outside.path(), &ancestor)
        }
        #[cfg(windows)]
        {
            std::os::windows::fs::symlink_dir(outside.path(), &ancestor)
        }
        #[cfg(not(any(unix, windows)))]
        {
            Ok(())
        }
    };
    if let Err(error) = linked {
        if host_lacks_dir_symlink(&error) {
            eprintln!("SKIP ancestor symlink: host cannot create a directory symlink");
            return;
        }
        panic!("ancestor symlink failed unexpectedly: {error}");
    }

    let result = SaveStream.begin(authorized, br#"{"format":1}"#);
    assert!(
        result.is_err(),
        "the swapped ancestor must refuse the write"
    );
    let entries: Vec<_> = fs::read_dir(outside.path().join("b"))
        .expect("mirrored directory reads")
        .collect();
    assert!(entries.is_empty(), "no file lands outside the root");
}

/// RED proof: an approved save resolved its parent through an ambient ancestor
/// open, so replacing an ancestor after authorization redirected the write
/// outside the approved directory. Green: the parent handle is retained at
/// authorization, so the swap cannot redirect the write.
#[test]
fn an_approved_ancestor_swapped_for_a_symlink_cannot_redirect_the_write() {
    let root = TestDir::new("approved-ancestor-root");
    let outside = TestDir::new("approved-ancestor-outside");
    fs::create_dir(outside.path().join("b")).expect("mirror directory is created");
    let ancestor = root.path().join("a");
    fs::create_dir_all(ancestor.join("b")).expect("nested directory is created");
    let authorized = LocalFileIo::new(root.path(), root.path().join("approvals.json"))
        .expect("authorizer opens")
        .authorize_save_target(&ancestor.join("b/out.ptz"))
        .expect("target is authorized before the swap");

    if let Err(error) = fs::remove_dir_all(&ancestor) {
        if retained_handle_keeps_dir(&error) {
            eprintln!("SKIP ancestor removal: the retained handle keeps it alive");
            return;
        }
        panic!("ancestor removal failed unexpectedly: {error}");
    }
    let linked = {
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(outside.path(), &ancestor)
        }
        #[cfg(windows)]
        {
            std::os::windows::fs::symlink_dir(outside.path(), &ancestor)
        }
        #[cfg(not(any(unix, windows)))]
        {
            Ok(())
        }
    };
    if let Err(error) = linked {
        if host_lacks_dir_symlink(&error) {
            eprintln!("SKIP ancestor symlink: host cannot create a directory symlink");
            return;
        }
        panic!("ancestor symlink failed unexpectedly: {error}");
    }

    let result = SaveStream.begin(authorized, br#"{"format":1}"#);
    assert!(
        result.is_err(),
        "the swapped ancestor must refuse the write"
    );
    let entries: Vec<_> = fs::read_dir(outside.path().join("b"))
        .expect("mirrored directory reads")
        .collect();
    assert!(
        entries.is_empty(),
        "no file lands outside the approved path"
    );
}

/// RED proof: the old cancel path returned on the cleanup error before
/// removing the session and releasing the path lock, so the next save to the
/// same path failed with E_CONFLICT. The error is still reported.
#[test]
fn failed_temp_cleanup_does_not_keep_the_path_reservation() {
    let directory = TestDir::new("cleanup-lock");
    let stream = SaveStream;
    let first = stream
        .begin(target(directory.path(), "cleanup-lock.ptz"), b"{}")
        .expect("first save starts");
    fail_next_temp_removal(first);
    assert!(stream.cancel(first).is_err(), "cleanup failure is reported");
    let second = stream
        .begin(target(directory.path(), "cleanup-lock.ptz"), b"{}")
        .expect("failed cleanup still releases the reservation");
    stream.end(second).expect("second save commits");
}
