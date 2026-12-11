use super::*;
use crate::destructive::durability::*;
use crate::destructive::error::*;
use crate::destructive::faults::*;
use crate::destructive::operations::*;
use crate::destructive::platform::*;
use crate::destructive::publish::*;
use crate::destructive::quarantine::*;
use crate::destructive::roots::*;
use crate::destructive::token::*;
use crate::tests::TestWorkspace;

use std::cell::Cell;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use cap_std::ambient_authority;
use cap_std::fs::Dir;
use serde_json::{Value, json};

// The injected metadata failure is a process-wide flag, so tests that
// call `stage` must not run at the same time.
static STAGE_LOCK: Mutex<()> = Mutex::new(());
static NEXT_TEST_DIR: AtomicU64 = AtomicU64::new(1);

/// Clear process-wide fault injections when a test ends, so a failed
/// assertion cannot leave a later test with an armed fault.
struct Faults;

impl Drop for Faults {
    fn drop(&mut self) {
        FAIL_SOURCE_COPY.store(false, Ordering::SeqCst);
        FAIL_RESTORE_PUBLISH.store(false, Ordering::SeqCst);
        FAIL_STAGE_BEFORE_MOVE.store(false, Ordering::SeqCst);
        SUBSTITUTE_SOURCE_WITH_DIRECTORY.store(false, Ordering::SeqCst);
        FAIL_STAGE_SYNC.store(false, Ordering::SeqCst);
        FAIL_PUBLISH_SYNC.store(false, Ordering::SeqCst);
        FAIL_RESTORE_SYNC.store(false, Ordering::SeqCst);
        FAIL_RESTORE_PROBE.store(false, Ordering::SeqCst);
    }
}

#[test]
fn quarantine_follows_the_root_containing_the_target() {
    let base = std::env::temp_dir().join(format!("photrez-quarantine-{}", new_id()));
    let first = base.join("first");
    let second = base.join("second");
    fs::create_dir_all(&first).expect("create first root");
    fs::create_dir_all(&second).expect("create second root");
    let target = fs::canonicalize(&second).expect("canonical second root");
    let roots = vec![first, second.clone()];
    let quarantine = quarantine_root_for(&target, &roots).expect("select quarantine");
    assert_eq!(quarantine, second.join(QUARANTINE_DIR));
    let _ = fs::remove_dir_all(&base);
}

/// RED proof: the root ranking counted raw path components, so a noisy
/// spelling of a shallow root outranked the deeper canonical root and
/// staging could leave the target filesystem. Green: the deepest canonical
/// root wins and the selected root is reopened by its canonical path.
#[test]
fn deepest_canonical_write_root_wins_over_raw_segments() {
    let base = std::env::temp_dir().join(format!("photrez-nested-roots-{}", new_id()));
    let deep = base.join("one").join("two").join("three");
    fs::create_dir_all(&deep).expect("create deep root");
    let noisy = base.join("one").join("..").join("one").join("two");
    let deep_canonical = fs::canonicalize(&deep).expect("canonical deep root");
    let target = deep_canonical.join("target.ptz");
    let roots = vec![noisy, deep];
    assert_eq!(
        fs::canonicalize(select_write_root(&target, &roots).expect("select root"))
            .expect("canonical selected root"),
        deep_canonical,
        "the deepest canonical root must win"
    );
    let _ = fs::remove_dir_all(&base);
}

/// RED proof: `prepare_destructive` issued a token for a file inside
/// quarantine and `delete_file` consumed it, so a confirmation could
/// authorize staging of a recovery record. Green: both calls refuse the
/// path before a token record or a claim is created.
#[test]
fn quarantine_paths_cannot_get_or_consume_a_token() {
    let _guard = STAGE_LOCK.lock().expect("stage lock");
    let base = std::env::temp_dir().join(format!("photrez-qpath-{}-", new_id()));
    let root = base.join("root");
    let quarantine = root.join(QUARANTINE_DIR);
    fs::create_dir_all(&quarantine).expect("quarantine exists");
    let root = fs::canonicalize(root).expect("canonical root");
    let inside = quarantine.join("record.bin");
    fs::write(&inside, b"keep me").expect("quarantine file exists");
    let roots = std::slice::from_ref(&root);
    let text = inside.to_string_lossy().to_string();

    let mut prepare = serde_json::Map::new();
    prepare.insert("operation".to_owned(), Value::from("delete_file"));
    prepare.insert("path".to_owned(), Value::from(text.clone()));
    let issued = execute("prepare_destructive", &prepare, true, &[], roots);
    assert_ne!(issued["ok"], true, "preparation refuses a quarantine path");

    // Even a token issued before the guard must not authorize the delete.
    let token = issued["result"]["confirmation_token"]
        .as_str()
        .unwrap_or("fallback-token")
        .to_owned();
    let mut call = serde_json::Map::new();
    call.insert("path".to_owned(), Value::from(text));
    call.insert("confirmation_token".to_owned(), Value::from(token));
    let deleted = execute("delete_file", &call, true, &[], roots);
    assert_ne!(deleted["ok"], true, "quarantine path cannot be deleted");
    assert_eq!(fs::read(&inside).expect("quarantine file kept"), b"keep me");

    // With the quarantine directory itself also configured as a root,
    // the deepest root must not reframe the recovery file as ordinary.
    let nested_roots = [root.clone(), quarantine.clone()];
    let issued = execute("prepare_destructive", &prepare, true, &[], &nested_roots);
    assert_ne!(
        issued["ok"], true,
        "preparation refuses a quarantine path under a nested root"
    );
    assert_eq!(fs::read(&inside).expect("quarantine file kept"), b"keep me");
    let _ = fs::remove_dir_all(&base);
}

/// RED: an invalid source spent the token before validation returned.
/// GREEN: a corrected source can retry with the same confirmation.
#[test]
fn overwrite_invalid_source_does_not_consume_confirmation() {
    let _guard = STAGE_LOCK.lock().expect("stage lock");
    let base = std::env::temp_dir().join(format!("photrez-source-{}-", new_id()));
    let read_root = base.join("read");
    let write_root = base.join("write");
    fs::create_dir_all(&read_root).expect("read root");
    fs::create_dir_all(&write_root).expect("write root");
    let read_root = fs::canonicalize(read_root).expect("canonical read root");
    let write_root = fs::canonicalize(write_root).expect("canonical write root");
    let target = write_root.join("target.ptz");
    let source = read_root.join("source.ptz");
    fs::write(&target, b"old bytes").expect("target exists");
    fs::create_dir(&source).expect("invalid source directory");

    let mut prepare = serde_json::Map::new();
    prepare.insert("operation".to_owned(), Value::from("overwrite_file"));
    prepare.insert(
        "path".to_owned(),
        Value::from(target.to_string_lossy().to_string()),
    );
    let prepared = execute(
        "prepare_destructive",
        &prepare,
        true,
        std::slice::from_ref(&read_root),
        std::slice::from_ref(&write_root),
    );
    assert_eq!(prepared["ok"], true, "prepare succeeds");
    let token = prepared["result"]["confirmation_token"]
        .as_str()
        .expect("token")
        .to_owned();
    let mut call = serde_json::Map::new();
    call.insert(
        "source".to_owned(),
        Value::from(source.to_string_lossy().to_string()),
    );
    call.insert(
        "path".to_owned(),
        Value::from(target.to_string_lossy().to_string()),
    );
    call.insert("confirmation_token".to_owned(), Value::from(token));

    let invalid = execute(
        "overwrite_file",
        &call,
        true,
        std::slice::from_ref(&read_root),
        std::slice::from_ref(&write_root),
    );
    let invalid_rejected = invalid["ok"] != true;
    let original_kept = fs::read(&target).expect("target kept");

    fs::remove_dir(&source).expect("remove invalid source");
    fs::write(&source, b"new bytes").expect("replace source with a file");
    let retried = execute(
        "overwrite_file",
        &call,
        true,
        std::slice::from_ref(&read_root),
        std::slice::from_ref(&write_root),
    );
    let retried_ok = retried["ok"] == true;
    let overwritten = fs::read(&target).expect("overwritten target");
    let _ = fs::remove_dir_all(&base);
    assert!(invalid_rejected, "a directory is not a source file");
    assert_eq!(original_kept, b"old bytes");
    assert!(retried_ok, "the same token remains usable");
    assert_eq!(overwritten, b"new bytes");
}

/// RED proof: overwrite consumed the token and staged the original before
/// publication was attempted, so an unusable staging volume left the
/// original quarantined and the token spent. Green: the volume check runs
/// first; the token record and claim stay and the original is untouched.
#[test]
fn overwrite_rejects_unusable_staging_before_consuming_the_token() {
    let _guard = STAGE_LOCK.lock().expect("stage lock");
    let base = std::env::temp_dir().join(format!("photrez-volume-{}-", new_id()));
    let read_root = base.join("read");
    let write_root = base.join("write");
    fs::create_dir_all(&read_root).expect("read root");
    fs::create_dir_all(&write_root).expect("write root");
    let read_root = fs::canonicalize(read_root).expect("canonical read root");
    let write_root = fs::canonicalize(write_root).expect("canonical write root");
    let target = write_root.join("target.ptz");
    let source = read_root.join("source.ptz");
    fs::write(&target, b"old bytes").expect("target exists");
    fs::write(&source, b"new bytes").expect("source exists");

    let mut prepare = serde_json::Map::new();
    prepare.insert("operation".to_owned(), Value::from("overwrite_file"));
    prepare.insert(
        "path".to_owned(),
        Value::from(target.to_string_lossy().to_string()),
    );
    let prepared = execute(
        "prepare_destructive",
        &prepare,
        true,
        std::slice::from_ref(&read_root),
        std::slice::from_ref(&write_root),
    );
    assert_eq!(prepared["ok"], true, "prepare succeeds");
    let token = prepared["result"]["confirmation_token"]
        .as_str()
        .expect("token")
        .to_owned();

    fs::write(write_root.join(QUARANTINE_DIR), b"blocker")
        .expect("quarantine path is occupied by a file");
    let mut call = serde_json::Map::new();
    call.insert(
        "source".to_owned(),
        Value::from(source.to_string_lossy().to_string()),
    );
    call.insert(
        "path".to_owned(),
        Value::from(target.to_string_lossy().to_string()),
    );
    call.insert("confirmation_token".to_owned(), Value::from(token.clone()));
    let result = execute(
        "overwrite_file",
        &call,
        true,
        std::slice::from_ref(&read_root),
        std::slice::from_ref(&write_root),
    );
    assert_ne!(result["ok"], true, "overwrite is refused");
    assert_eq!(fs::read(&target).expect("original kept"), b"old bytes");
    let record = write_root
        .join(TOKEN_DIR)
        .join(token_name(&token).expect("token name"));
    assert!(record.is_file(), "token record survives");
    assert!(
        !write_root
            .join(TOKEN_DIR)
            .join(format!("{TOKEN_PREFIX}{token}.used"))
            .exists(),
        "no claim was created"
    );
    let _ = fs::remove_dir_all(&base);
}

/// RED proof: `read_authorized_source` buffered the whole source and the
/// original was staged before the bytes were written, so a copy failure
/// left the original quarantined. Green: bytes stream into an exclusive
/// temp before staging; a failed copy removes that temp and leaves both
/// the source and the target untouched.
#[test]
fn overwrite_copy_failure_leaves_the_original_in_place() {
    let _guard = STAGE_LOCK.lock().expect("stage lock");
    let _faults = Faults;
    FAIL_SOURCE_COPY.store(true, Ordering::SeqCst);
    let base = std::env::temp_dir().join(format!("photrez-copy-{}-", new_id()));
    let read_root = base.join("read");
    let write_root = base.join("write");
    fs::create_dir_all(&read_root).expect("read root");
    fs::create_dir_all(&write_root).expect("write root");
    let read_root = fs::canonicalize(read_root).expect("canonical read root");
    let write_root = fs::canonicalize(write_root).expect("canonical write root");
    let source = read_root.join("source.ptz");
    let target = write_root.join("target.ptz");
    let source_bytes = vec![7u8; 1 << 20];
    fs::write(&source, &source_bytes).expect("large source");
    fs::write(&target, b"old bytes").expect("target exists");

    let mut prepare = serde_json::Map::new();
    prepare.insert("operation".to_owned(), Value::from("overwrite_file"));
    prepare.insert(
        "path".to_owned(),
        Value::from(target.to_string_lossy().to_string()),
    );
    let prepared = execute(
        "prepare_destructive",
        &prepare,
        true,
        std::slice::from_ref(&read_root),
        std::slice::from_ref(&write_root),
    );
    let token = prepared["result"]["confirmation_token"]
        .as_str()
        .expect("token")
        .to_owned();

    let mut call = serde_json::Map::new();
    call.insert(
        "source".to_owned(),
        Value::from(source.to_string_lossy().to_string()),
    );
    call.insert(
        "path".to_owned(),
        Value::from(target.to_string_lossy().to_string()),
    );
    call.insert("confirmation_token".to_owned(), Value::from(token));
    let result = execute(
        "overwrite_file",
        &call,
        true,
        std::slice::from_ref(&read_root),
        std::slice::from_ref(&write_root),
    );
    assert_ne!(result["ok"], true, "copy failure is reported");
    assert_eq!(
        result["error"]["code"], "copy_failed",
        "the injected copy failure was reached, not an early probe refusal"
    );
    assert!(
        !FAIL_SOURCE_COPY.load(Ordering::SeqCst),
        "the copy consumed the injected fault"
    );
    assert_eq!(
        fs::read(&target).expect("target kept"),
        b"old bytes",
        "original was not staged"
    );
    assert_eq!(
        fs::read(&source).expect("source kept"),
        source_bytes,
        "source is still intact"
    );
    let quarantine = write_root.join(QUARANTINE_DIR);
    let leftovers: Vec<_> = fs::read_dir(&quarantine)
        .expect("quarantine exists")
        .filter_map(|entry| entry.ok())
        .collect();
    assert!(leftovers.is_empty(), "failed copy left no temp file");
    let _ = fs::remove_dir_all(&base);
}

/// RED proof: overwrite hid a hard-link error with the restore rename
/// fallback. Green: it reports the error and restores the staged original.
/// Overwrite a target whose access the caller narrowed. `restrict` runs
/// after the target exists and before the token is prepared, so each
/// platform narrows its own access. Returns the tool result and whether the
/// replacement kept that restriction.
#[cfg(any(unix, windows))]
fn overwrite_a_restricted_target(
    label: &str,
    restrict: impl FnOnce(&Path),
) -> (Value, bool, Vec<u8>) {
    let _guard = STAGE_LOCK.lock().expect("stage lock");
    let base = std::env::temp_dir().join(format!("photrez-{label}-{}", new_id()));
    let read_root = base.join("read");
    let write_root = base.join("write");
    fs::create_dir_all(&read_root).expect("read root");
    fs::create_dir_all(&write_root).expect("write root");
    let read_root = fs::canonicalize(read_root).expect("canonical read root");
    let write_root = fs::canonicalize(write_root).expect("canonical write root");
    let source = read_root.join("source.ptz");
    let target = write_root.join("target.ptz");
    fs::write(&source, b"new bytes").expect("source exists");
    fs::write(&target, b"old bytes").expect("target exists");
    restrict(&target);
    #[cfg(windows)]
    let label_before = replacement_dacl::mandatory_label_rid(&target);

    let mut prepare = serde_json::Map::new();
    prepare.insert("operation".to_owned(), Value::from("overwrite_file"));
    prepare.insert(
        "path".to_owned(),
        Value::from(target.to_string_lossy().to_string()),
    );
    let prepared = execute(
        "prepare_destructive",
        &prepare,
        true,
        std::slice::from_ref(&read_root),
        std::slice::from_ref(&write_root),
    );
    let token = prepared["result"]["confirmation_token"]
        .as_str()
        .expect("token")
        .to_owned();
    let mut call = serde_json::Map::new();
    call.insert(
        "source".to_owned(),
        Value::from(source.to_string_lossy().to_string()),
    );
    call.insert(
        "path".to_owned(),
        Value::from(target.to_string_lossy().to_string()),
    );
    call.insert("confirmation_token".to_owned(), Value::from(token));

    let result = execute(
        "overwrite_file",
        &call,
        true,
        std::slice::from_ref(&read_root),
        std::slice::from_ref(&write_root),
    );
    #[cfg(unix)]
    let kept = {
        use std::os::unix::fs::PermissionsExt;
        fs::metadata(&target)
            .expect("replacement exists")
            .permissions()
            .mode()
            & 0o777
            == 0o600
    };
    #[cfg(windows)]
    let kept = replacement_dacl::dacl_is_protected(&target).unwrap_or(false)
        && replacement_dacl::mandatory_label_rid(&target) == label_before;
    let target_bytes = fs::read(&target).unwrap_or_default();
    let _ = fs::remove_dir_all(&base);
    (result, kept, target_bytes)
}

/// RED proof: the replacement temp used the process default creation mode,
/// so an overwrite of a 0600 file could publish 0644 under a 022 umask.
/// Green: the temp carries the replaced file's mode bits.
#[cfg(unix)]
#[test]
fn overwrite_keeps_the_target_permission_bits() {
    use std::os::unix::fs::PermissionsExt;

    let (result, kept, _target_bytes) = overwrite_a_restricted_target("overwrite-mode", |target| {
        fs::set_permissions(target, fs::Permissions::from_mode(0o600)).expect("target mode");
    });

    assert_eq!(result["ok"], true);
    assert!(kept, "the replacement must not widen read access");
}

/// RED proof: a replacement was created in quarantine, so its group came
/// from the creating process or that directory instead of from the target.
/// GREEN: the target owner, group, and mode are applied through the
/// replacement's descriptor before any bytes are written, and a target that
/// cannot be read for its access policy refuses the write.
#[cfg(unix)]
#[test]
fn replacement_carries_the_target_owner_and_mode() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    let (_workspace, base, _dir) = test_dir();
    let temp = base.join("replacement.bin");
    fs::write(&temp, b"bytes").expect("temp exists");
    let before = fs::metadata(&temp).expect("temp metadata");
    let root = cap_std::fs::Dir::open_ambient_dir(&base, cap_std::ambient_authority())
        .expect("ambient dir");
    let file = root.open("replacement.bin").expect("temp opens");
    preserve_replacement_policy(&file, 0o640, before.uid(), before.gid(), None)
        .expect("the current owner is accepted");
    drop(file);
    let after = fs::metadata(&temp).expect("temp metadata");
    assert_eq!((after.uid(), after.gid()), (before.uid(), before.gid()));
    assert_eq!(after.permissions().mode() & 0o777, 0o640);
    assert!(
        read_replacement_policy(&root, Path::new("missing")).is_err(),
        "a target that cannot supply its access policy refuses the write"
    );
    let _ = fs::remove_dir_all(&base);
}

/// RED proof: only the mode and owner were copied, so an extended access ACL
/// on the replaced file was lost and its group mode bits could grant more.
/// GREEN: the access ACL is copied through the replacement's descriptor.
/// The check skips when the host cannot create an ACL to copy.
#[cfg(target_os = "linux")]
#[test]
fn replacement_copies_an_extended_access_acl() {
    use cap_std::fs::{OpenOptions, OpenOptionsExt};
    use std::os::unix::fs::PermissionsExt;

    let (_workspace, base, _dir) = test_dir();
    let original = base.join("original.bin");
    fs::write(&original, b"bytes").expect("original exists");
    let status = std::process::Command::new("setfacl")
        .args(["-m", "u:nobody:r"])
        .arg(&original)
        .status();
    if !matches!(status, Ok(status) if status.success()) {
        eprintln!("setfacl is unavailable; skipping the access ACL copy check");
        return;
    }
    let root = cap_std::fs::Dir::open_ambient_dir(&base, cap_std::ambient_authority())
        .expect("ambient dir");
    let source = root.open("original.bin").expect("original opens");
    let (mode, uid, gid, acl) =
        read_replacement_policy(&root, Path::new("original.bin")).expect("policy is readable");
    let Some(acl) = acl else {
        eprintln!("filesystem did not store an access ACL; skipping the copy check");
        return;
    };

    let mut options = OpenOptions::new();
    options.write(true).create_new(true).mode(mode & 0o7777);
    let replacement = root
        .open_with(Path::new("replacement.bin"), &options)
        .expect("replacement exists");
    preserve_replacement_policy(&replacement, mode, uid, gid, Some(&acl))
        .expect("the access ACL is applied");
    drop(replacement);
    drop(source);

    let replacement = root.open("replacement.bin").expect("replacement opens");
    let copied = crate::unix_policy::read_access_acl(&replacement)
        .expect("replacement ACL is readable")
        .expect("the replacement keeps an access ACL");
    assert_eq!(copied.bytes(), acl.bytes());
    assert_eq!(
        fs::metadata(base.join("replacement.bin"))
            .expect("replacement metadata")
            .permissions()
            .mode()
            & 0o777,
        mode & 0o777
    );
    let _ = fs::remove_dir_all(&base);
}

/// RED proof: a temp created under a quarantine default ACL kept the
/// inherited entries, so another user could read the replacement bytes.
/// GREEN: creation removes them through the descriptor before any write.
#[cfg(target_os = "linux")]
#[test]
fn replacement_creation_clears_an_inherited_access_acl() {
    use std::os::unix::fs::PermissionsExt;

    let (_workspace, base, _dir) = test_dir();
    let quarantine = base.join(QUARANTINE_DIR);
    fs::create_dir_all(&quarantine).expect("quarantine exists");
    let status = std::process::Command::new("setfacl")
        .args(["-d", "-m", "u:nobody:r"])
        .arg(&quarantine)
        .status();
    if !matches!(status, Ok(status) if status.success()) {
        eprintln!("setfacl is unavailable; skipping the inherited ACL check");
        return;
    }
    let root = cap_std::fs::Dir::open_ambient_dir(&base, cap_std::ambient_authority())
        .expect("ambient dir");
    let relative = Path::new(QUARANTINE_DIR).join("replacement.bin");
    let file = create_replacement_file(&root, &relative).expect("replacement exists");
    assert!(
        crate::unix_policy::read_access_acl(&file)
            .expect("replacement ACL is readable")
            .is_none(),
        "the replacement must not inherit the quarantine access ACL"
    );
    assert_eq!(
        std::fs::metadata(base.join(&relative))
            .expect("replacement metadata")
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
    let _ = fs::remove_dir_all(&base);
}

/// macOS stores the added entry as a filesec ACL and does not implement
/// `acl_delete_fd_np`; clearing must use the kernel's explicit removal.
#[cfg(target_os = "macos")]
#[test]
fn clearing_a_macos_acl_removes_the_extended_entries() {
    let (_workspace, base, _dir) = test_dir();
    let path = base.join("acl.bin");
    fs::write(&path, b"bytes").expect("file exists");
    let status = std::process::Command::new("chmod")
        .args(["+a", "everyone allow read"])
        .arg(&path)
        .status();
    if !matches!(status, Ok(status) if status.success()) {
        eprintln!("chmod could not add an ACL; skipping the macOS ACL check");
        return;
    }
    let root = cap_std::fs::Dir::open_ambient_dir(&base, cap_std::ambient_authority())
        .expect("ambient dir");
    let file = root.open("acl.bin").expect("file opens");
    assert!(
        crate::unix_policy::read_access_acl(&file)
            .expect("ACL is readable")
            .is_some(),
        "the test file must carry the added ACL"
    );
    crate::unix_policy::clear_access_acl(&file).expect("the ACL is removed");
    assert!(
        crate::unix_policy::read_access_acl(&file)
            .expect("ACL is readable")
            .is_none(),
        "the removed ACL must not remain as an extended entry"
    );
    let _ = fs::remove_dir_all(&base);
}

/// RED proof: the replacement temp was created in the quarantine directory
/// and inherited its DACL, so a target whose DACL was protected and did not
/// inherit lost that state on overwrite. Green: the replacement carries
/// the DACL of the file staging actually moved, read from the staged
/// entry after the rename, so a swapped target cannot lend it a stale
/// policy.
#[cfg(windows)]
#[test]
fn overwrite_keeps_the_target_dacl() {
    let (result, kept, _target_bytes) = overwrite_a_restricted_target("overwrite-dacl", |target| {
        replacement_dacl::copy_dacl(target, target).expect("protect the target dacl");
        assert!(
            replacement_dacl::dacl_is_protected(target).expect("read target dacl"),
            "the fixture target must start protected"
        );
    });

    assert_eq!(result["ok"], true);
    assert!(kept, "the replacement must keep the target DACL");
}

/// RED before fix: overwrite copied only the DACL, so a HIGH-labeled
/// target was replaced by a temp carrying the default (medium) label.
/// GREEN: the staged file's mandatory label rides along with the DACL.
#[cfg(windows)]
#[test]
fn overwrite_keeps_the_target_mandatory_label() {
    // A medium-integrity shell cannot raise a label to HIGH (OS error
    // 1299); the admin CI runner proves the full path, like the
    // foreign-owner fixture skips on error 1300.
    let stamped = std::cell::Cell::new(true);
    let (result, kept, _bytes) = overwrite_a_restricted_target("overwrite-label", |target| {
        replacement_dacl::copy_dacl(target, target).expect("protect the target dacl");
        match replacement_dacl::set_high_label_for_test(target) {
            Ok(()) => assert_eq!(
                replacement_dacl::mandatory_label_rid(target),
                Some(12_288),
                "the fixture target starts HIGH"
            ),
            Err(error) if matches!(error.raw_os_error(), Some(1299 | 1314)) => {
                stamped.set(false);
            }
            Err(error) => panic!("stamp the target HIGH: {error}"),
        }
    });
    if !stamped.get() {
        return;
    }

    assert_eq!(result["ok"], true, "{result}");
    assert!(kept, "the replacement keeps the target DACL and label");
}

/// The handle-bound copy must transfer the opened source file's DACL
/// to the target: protecting the source, then copying from its open
/// handle, leaves the target protected without resolving the source
/// pathname again.
#[cfg(windows)]
#[test]
fn copy_dacl_from_handle_binds_the_opened_source() {
    let (_workspace, base, _dir) = test_dir();
    let source = base.join("source.ptz");
    let dest = base.join("dest.ptz");
    fs::write(&source, b"source bytes").expect("source exists");
    fs::write(&dest, b"dest bytes").expect("dest exists");
    replacement_dacl::copy_dacl(&source, &source).expect("protect the source dacl");
    assert!(
        replacement_dacl::dacl_is_protected(&source).expect("read source dacl"),
        "the fixture source must start protected"
    );
    assert!(
        !replacement_dacl::dacl_is_protected(&dest).unwrap_or(true),
        "the fixture dest must start unprotected"
    );

    let source_file = fs::File::open(&source).expect("open source");
    replacement_dacl::copy_dacl_from_handle(&source_file, &dest)
        .expect("handle-bound copy succeeds");
    assert!(
        replacement_dacl::dacl_is_protected(&dest).expect("read dest dacl"),
        "the dest keeps the opened source's DACL"
    );
    let _ = fs::remove_dir_all(&base);
}

/// RED before fix: the replacement temp kept the agent's owner, so
/// overwriting a file owned by another principal silently changed
/// owner-relative access. GREEN: the overwrite is refused before
/// staging and the target bytes are untouched. The fixture needs
/// SeTakeOwnershipPrivilege (present on admin runners); without it
/// the test reports and returns instead of passing silently.
#[cfg(windows)]
#[test]
fn overwrite_refuses_a_target_owned_by_another_principal() {
    let mut fixture_error: Option<String> = None;
    let (result, _kept, target_bytes) =
        overwrite_a_restricted_target("overwrite-owner", |target| {
            match replacement_dacl::set_foreign_owner_for_test(target) {
                Ok(()) => assert!(
                    replacement_dacl::require_path_agent_owner(target).is_err(),
                    "the fixture target must start foreign-owned"
                ),
                // 1300 = ERROR_NOT_ALL_ASSIGNED: the privilege is absent
                // from this token (non-admin host), so the fixture
                // cannot be built here. Every other failure is real.
                Err(error) if error.raw_os_error() == Some(1300) => {
                    fixture_error = Some(error.to_string())
                }
                Err(error) => {
                    panic!("foreign-owner fixture must succeed on this host: {error}")
                }
            }
        });
    if let Some(error) = fixture_error {
        eprintln!("skipping foreign-owner fixture (needs SeTakeOwnershipPrivilege): {error}");
        return;
    }

    assert_eq!(result["ok"], false, "{result}");
    assert!(
        result["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .contains("another principal"),
        "{result}"
    );
    assert_eq!(target_bytes, b"old bytes", "the target is unchanged");
}

#[test]
fn overwrite_hard_link_failure_restores_the_original() {
    let _guard = STAGE_LOCK.lock().expect("stage lock");
    let _faults = Faults;
    FAIL_HARD_LINK.with(|flag| flag.set(false));
    HARD_LINK_FALLBACK_USED.with(|flag| flag.set(false));
    let base = std::env::temp_dir().join(format!("photrez-overwrite-link-{}", new_id()));
    let read_root = base.join("read");
    let write_root = base.join("write");
    fs::create_dir_all(&read_root).expect("read root");
    fs::create_dir_all(&write_root).expect("write root");
    let read_root = fs::canonicalize(read_root).expect("canonical read root");
    let write_root = fs::canonicalize(write_root).expect("canonical write root");
    let source = read_root.join("source.ptz");
    let target = write_root.join("target.ptz");
    fs::write(&source, b"new bytes").expect("source exists");
    fs::write(&target, b"old bytes").expect("target exists");

    let mut prepare = serde_json::Map::new();
    prepare.insert("operation".to_owned(), Value::from("overwrite_file"));
    prepare.insert(
        "path".to_owned(),
        Value::from(target.to_string_lossy().to_string()),
    );
    let prepared = execute(
        "prepare_destructive",
        &prepare,
        true,
        std::slice::from_ref(&read_root),
        std::slice::from_ref(&write_root),
    );
    let token = prepared["result"]["confirmation_token"]
        .as_str()
        .expect("token")
        .to_owned();
    let mut call = serde_json::Map::new();
    call.insert(
        "source".to_owned(),
        Value::from(source.to_string_lossy().to_string()),
    );
    call.insert(
        "path".to_owned(),
        Value::from(target.to_string_lossy().to_string()),
    );
    call.insert("confirmation_token".to_owned(), Value::from(token));

    FAIL_HARD_LINK.with(|flag| flag.set(true));
    let result = execute(
        "overwrite_file",
        &call,
        true,
        std::slice::from_ref(&read_root),
        std::slice::from_ref(&write_root),
    );
    let succeeded = result["ok"] == true;
    let error_code = result["error"]["code"].clone();
    let rolled_back = result["error"]["rolled_back"].clone();
    let target_bytes = fs::read(&target).expect("target remains");
    let used_restore_fallback = HARD_LINK_FALLBACK_USED.with(Cell::get);
    let leftovers: Vec<_> = fs::read_dir(write_root.join(QUARANTINE_DIR))
        .expect("quarantine exists")
        .filter_map(|entry| entry.ok())
        .collect();
    let _ = fs::remove_dir_all(&base);

    assert!(!succeeded, "hard-link failure is reported");
    assert_eq!(error_code, "write_failed");
    assert_eq!(rolled_back, true);
    assert_eq!(target_bytes, b"old bytes");
    assert!(
        !used_restore_fallback,
        "overwrite does not use restore fallback"
    );
    assert!(
        leftovers.is_empty(),
        "rollback removes staged and temporary files"
    );
}

/// RED: a failed directory sync after a successful hard link called
/// `recover`, so the caller saw `write_failed` and a failed rollback while
/// the replacement was already visible. GREEN: the result says the file is
/// published, names it, and leaves the previous bytes recoverable.
#[test]
fn overwrite_that_published_before_a_failed_sync_is_not_a_failed_write() {
    let _guard = STAGE_LOCK.lock().expect("stage lock");
    let _faults = Faults;
    FAIL_HARD_LINK.with(|flag| flag.set(false));
    FAIL_PUBLISH_SYNC.store(true, Ordering::SeqCst);
    let base = std::env::temp_dir().join(format!("photrez-overwrite-sync-{}", new_id()));
    let read_root = base.join("read");
    let write_root = base.join("write");
    fs::create_dir_all(&read_root).expect("read root");
    fs::create_dir_all(&write_root).expect("write root");
    let read_root = fs::canonicalize(read_root).expect("canonical read root");
    let write_root = fs::canonicalize(write_root).expect("canonical write root");
    let source = read_root.join("source.ptz");
    let target = write_root.join("target.ptz");
    fs::write(&source, b"new bytes").expect("source exists");
    fs::write(&target, b"old bytes").expect("target exists");

    let mut prepare = serde_json::Map::new();
    prepare.insert("operation".to_owned(), Value::from("overwrite_file"));
    prepare.insert(
        "path".to_owned(),
        Value::from(target.to_string_lossy().to_string()),
    );
    let prepared = execute(
        "prepare_destructive",
        &prepare,
        true,
        std::slice::from_ref(&read_root),
        std::slice::from_ref(&write_root),
    );
    let token = prepared["result"]["confirmation_token"]
        .as_str()
        .expect("token")
        .to_owned();
    let mut call = serde_json::Map::new();
    call.insert(
        "source".to_owned(),
        Value::from(source.to_string_lossy().to_string()),
    );
    call.insert(
        "path".to_owned(),
        Value::from(target.to_string_lossy().to_string()),
    );
    call.insert("confirmation_token".to_owned(), Value::from(token));

    let result = execute(
        "overwrite_file",
        &call,
        true,
        std::slice::from_ref(&read_root),
        std::slice::from_ref(&write_root),
    );
    let target_bytes = fs::read(&target).expect("target remains");
    let entry_id = result["error"]["entry_id"]
        .as_str()
        .expect("recovery id")
        .to_owned();
    let staged = write_root
        .join(QUARANTINE_DIR)
        .join(format!("{entry_id}.bin"));
    let staged_exists = staged.is_file();
    let _ = fs::remove_dir_all(&base);

    assert_eq!(result["ok"], false, "a lost sync is not a clean success");
    assert_eq!(result["error"]["code"], "published");
    assert_eq!(
        result["error"]["output_path"].as_str(),
        Some(target.to_string_lossy().as_ref())
    );
    assert_eq!(target_bytes, b"new bytes", "the replacement is visible");
    assert!(
        staged_exists,
        "the previous file stays recoverable under the entry id"
    );
}

/// RED proof: the old path moved the original into quarantine before
/// writing metadata, then deleted the staged file when that write failed,
/// destroying the only copy. Green: the record is written first, so a
/// failure leaves the original at its path.
#[test]
fn metadata_failure_leaves_the_original_in_place() {
    let _guard = STAGE_LOCK.lock().expect("stage lock");
    let base = std::env::temp_dir().join(format!("photrez-stage-meta-{}", new_id()));
    fs::create_dir_all(&base).expect("test root is created");
    let base = fs::canonicalize(&base).expect("root canonicalizes");
    let target = base.join("target.ptz");
    fs::write(&target, b"original bytes").expect("original is written");
    FAIL_STAGE_METADATA.store(true, Ordering::SeqCst);
    let roots = std::slice::from_ref(&base);
    let result = stage(&target, "overwrite_file", roots);
    assert!(result.is_err(), "metadata failure is reported");
    assert_eq!(
        fs::read(&target).expect("original still exists"),
        b"original bytes"
    );
    let quarantine = base.join(QUARANTINE_DIR);
    let leftovers: Vec<_> = fs::read_dir(&quarantine)
        .expect("quarantine exists")
        .filter_map(|entry| entry.ok())
        .collect();
    assert!(leftovers.is_empty(), "staged copy was moved back");
    let _ = fs::remove_dir_all(&base);
}

#[test]
fn generated_ids_carry_a_process_sequence() {
    // RED before fix: the id held only the process id and the clock, so
    // two stages on one nanosecond under different roots collided.
    let id = new_id();
    assert_eq!(
        id.split('-').count(),
        4,
        "the id must carry a process sequence and OS randomness: {id}"
    );
    assert_ne!(new_id(), new_id(), "two generated ids must differ");
}

#[test]
fn post_stage_failure_names_the_recovery_command_for_plain_cli() {
    // Plain CLI output omits the structured error fields, so the id must
    // reach `next_action` as well as `entry_id`. The command must also
    // carry `--allow-destructive` and the applicable `--write-root`, or
    // a fresh CLI process rejects it or cannot find the record. A root
    // with a space is quoted for the platform shell so the printed
    // command stays valid.
    let value = post_stage_failed(
        error("write_failed", "denied".to_owned()),
        "entry-7",
        Path::new("/tmp/root with space"),
    );
    assert_eq!(value["error"]["entry_id"], "entry-7");
    let action = value["error"]["next_action"].as_str().expect("next action");
    assert!(action.contains("restore-quarantine"), "{action}");
    assert!(action.contains("--entry-id entry-7"), "{action}");
    assert!(action.contains("--allow-destructive"), "{action}");
    #[cfg(windows)]
    assert!(
        action.contains("--write-root \"/tmp/root with space\""),
        "{action}"
    );
    #[cfg(not(windows))]
    assert!(
        action.contains("--write-root '/tmp/root with space'"),
        "{action}"
    );
    assert_eq!(shell_quote_path(Path::new("/tmp/plain")), "/tmp/plain");
    #[cfg(windows)]
    assert_eq!(
        shell_quote_path(Path::new(r"C:\work files\it's")),
        "\"C:\\work files\\it's\""
    );
    #[cfg(not(windows))]
    assert_eq!(shell_quote_path(Path::new("/tmp/it's")), "'/tmp/it'\\''s'");
}

#[test]
fn published_unconfirmed_names_the_recovery_entry() {
    let value = published_unconfirmed("entry-9", Path::new("/root/doc.ptz"));
    assert_eq!(value["error"]["code"], "published_unconfirmed");
    assert_eq!(value["error"]["entry_id"], "entry-9");
    let action = value["error"]["next_action"].as_str().expect("next action");
    assert!(action.contains("entry-9"), "{action}");
    assert!(
        value["error"].get("output_path").is_none(),
        "a stale path is never reported as the output: {value}"
    );
}

#[test]
fn write_failed_marks_a_successful_rollback() {
    let value = write_failed(
        &std::io::Error::other("disk full"),
        Ok(PathBuf::from("target")),
        "entry-1",
    );
    assert_eq!(value["error"]["rolled_back"], true);
    assert!(value["error"].get("entry_id").is_none());
}

#[test]
fn write_failed_reports_entry_id_when_rollback_fails() {
    let rollback = Err(error(
        "recovery_failed",
        "cannot restore file: denied".to_owned(),
    ));
    let value = write_failed(&std::io::Error::other("disk full"), rollback, "entry-1");
    assert_eq!(value["error"]["rolled_back"], false);
    assert_eq!(value["error"]["entry_id"], "entry-1");
    let message = value["error"]["message"].as_str().expect("message");
    assert!(message.contains("rollback failed"));
    let action = value["error"]["next_action"].as_str().expect("next action");
    assert!(action.contains("restore_quarantine"));
}

#[test]
fn write_failed_preserves_an_unconfirmed_rollback_outcome() {
    // RED before fix: an unconfirmed rollback was rewritten as a
    // rollback failure telling the caller to retry restore by id,
    // although the staged name had already moved. GREEN: the
    // unconfirmed outcome and its guidance pass through intact.
    let rollback = Err(published_unconfirmed("entry-1", Path::new("target.ptz")));
    let value = write_failed(&std::io::Error::other("disk full"), rollback, "entry-1");
    assert_eq!(value["error"]["code"], "published_unconfirmed");
    assert_eq!(value["error"]["entry_id"], "entry-1");
    let action = value["error"]["next_action"].as_str().expect("next action");
    assert!(action.contains("locate the moved"), "{action}");
    assert!(!action.contains("retry recovery"), "{action}");
}

/// RED: a rollback that put the original back but failed its flush was
/// reported as a failed rollback, telling the caller the file did not
/// change. GREEN: it reports the restored-but-not-durable state and keeps
/// the recovery record instead of asking for another overwrite.
#[test]
fn write_failed_reports_a_visible_but_not_durable_rollback() {
    let rollback = Err(error(
        "restored_not_durable",
        "the file is at its original path but the entry is not durable yet".to_owned(),
    ));
    let value = write_failed(&std::io::Error::other("disk full"), rollback, "entry-1");
    assert_eq!(value["error"]["rolled_back"], true);
    assert_eq!(value["error"]["durable"], false);
    assert_eq!(value["error"]["entry_id"], "entry-1");
    let message = value["error"]["message"].as_str().expect("message");
    assert!(message.contains("not durable"), "{message}");
    let action = value["error"]["next_action"].as_str().expect("next action");
    assert!(action.contains("Do not retry"), "{action}");
}

fn test_workspace() -> (TestWorkspace, PathBuf) {
    let id = NEXT_TEST_DIR.fetch_add(1, Ordering::Relaxed);
    let workspace = TestWorkspace::new(&format!("fixer-{id}"));
    let base = workspace.path().to_path_buf();
    (workspace, base)
}

fn test_dir() -> (TestWorkspace, PathBuf, Dir) {
    let (workspace, base) = test_workspace();
    let dir = Dir::open_ambient_dir(&base, ambient_authority()).expect("open test root");
    (workspace, base, dir)
}

/// Restore recreates a missing parent chain, and a file that occupies a
/// parent name is refused instead of renamed over. The per-directory sync is
/// not observable here; it only runs where the platform supports it.
#[test]
fn restore_parent_chain_is_recreated_and_a_file_occupant_is_refused() {
    let (_workspace, base, root) = test_dir();
    create_durable_parents(&root, &base, Path::new("a/b/doc.ptz")).expect("recreate two parents");
    assert!(base.join("a/b").is_dir(), "nested parents must exist");
    // A recreated parent starts owner-only, so a file that was private
    // through its parent does not become readable to other accounts.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for recreated in [base.join("a"), base.join("a/b")] {
            let mode = fs::metadata(&recreated)
                .expect("recreated parent")
                .permissions()
                .mode();
            assert_eq!(
                mode & 0o777,
                0o700,
                "{} must be owner-only",
                recreated.display()
            );
        }
    }
    #[cfg(windows)]
    for recreated in [base.join("a"), base.join("a/b")] {
        assert!(
            replacement_dacl::dacl_is_protected(&recreated).expect("recreated parent dacl"),
            "{} must carry a protected DACL",
            recreated.display()
        );
    }
    fs::write(base.join("a/b/occupied"), b"not a directory").expect("write occupant");
    let error = create_durable_parents(&root, &base, Path::new("a/b/occupied/doc.ptz"))
        .expect_err("a file cannot stand in for a parent directory");
    assert_eq!(error.kind(), std::io::ErrorKind::AlreadyExists);
}

/// RED proof: the fixed-sibling `fs::write` replaced or followed a file
/// created at that path by another writer. With that behavior the second
/// create would succeed and the first bytes would be lost. Green:
/// `create_new` refuses the occupied path and keeps the original bytes.
#[test]
fn create_new_file_refuses_to_replace_a_sibling() {
    let (_workspace, base, dir) = test_dir();
    let temp = Path::new("temp.bin");
    create_new_file(&dir, temp)
        .and_then(|mut file| file.write_all(b"first bytes"))
        .expect("first create succeeds");
    assert!(
        create_new_file(&dir, temp).is_err(),
        "second create must not replace the first"
    );
    assert_eq!(
        fs::read(base.join(temp)).expect("first file kept"),
        b"first bytes"
    );
    let _ = fs::remove_dir_all(&base);
}

/// RED proof: the old final `fs::rename(temp, target)` replaced a file
/// published after staging; the assertion on `other writer` would fail.
/// Green: the hard link is refused, both files stay, and a later publish
/// succeeds once the destination is free.
#[test]
fn publish_no_replace_preserves_a_file_published_after_staging() {
    let _guard = STAGE_LOCK.lock().expect("stage lock");
    let (_workspace, base, dir) = test_dir();
    let from = Path::new("new.bin");
    let to = Path::new("target.bin");
    create_new_file(&dir, from)
        .and_then(|mut file| file.write_all(b"new bytes"))
        .expect("temp is created");
    fs::write(base.join(to), b"other writer").expect("other writer publishes first");

    assert!(
        publish_no_replace(&dir, from, &dir, to, false).is_err(),
        "occupied destination is refused"
    );
    assert_eq!(
        fs::read(base.join(to)).expect("published file kept"),
        b"other writer"
    );
    assert_eq!(fs::read(base.join(from)).expect("temp kept"), b"new bytes");

    fs::remove_file(base.join(to)).expect("remove the other writer's file");
    assert!(matches!(
        publish_no_replace(&dir, from, &dir, to, false).expect("publish once the path is free"),
        Publish::Durable
    ));
    assert_eq!(
        fs::read(base.join(to)).expect("new bytes published"),
        b"new bytes"
    );
    assert!(
        fs::metadata(base.join(from)).is_err(),
        "temp was consumed by the publish"
    );
    let _ = fs::remove_dir_all(&base);
}

/// RED: every hard-link failure selected the rename fallback, so a
/// transient error moved the staged bytes and the no-replace guarantee was
/// lost. GREEN: a failure that a probe does not attribute to missing link
/// support leaves the staged file and the destination untouched.
#[test]
fn publish_no_replace_keeps_the_stage_on_a_transient_link_failure() {
    let _guard = STAGE_LOCK.lock().expect("stage lock");
    let (_workspace, base, dir) = test_dir();
    let from = Path::new("new.bin");
    let to = Path::new("target.bin");
    create_new_file(&dir, from)
        .and_then(|mut file| file.write_all(b"new bytes"))
        .expect("temp is created");
    FAIL_HARD_LINK_TRANSIENT.with(|flag| flag.set(true));

    let error = publish_no_replace(&dir, from, &dir, to, false)
        .expect_err("a transient failure is reported");

    assert_eq!(error.kind(), std::io::ErrorKind::Other);
    assert!(
        fs::metadata(base.join(to)).is_err(),
        "no fallback publication happens"
    );
    assert_eq!(fs::read(base.join(from)).expect("temp kept"), b"new bytes");
    assert!(!HARD_LINK_FALLBACK_USED.with(Cell::get));
    let _ = fs::remove_dir_all(&base);
}

/// A permission error is ambiguous: Linux exFAT reports a missing link
/// operation with it, and a host policy can deny a link on a volume that
/// supports one. Neither case may select the non-atomic rename fallback, so
/// the staged file and the destination stay untouched.
#[test]
fn publish_no_replace_keeps_the_stage_when_a_link_is_denied() {
    let _guard = STAGE_LOCK.lock().expect("stage lock");
    let (_workspace, base, dir) = test_dir();
    let from = Path::new("new.bin");
    let to = Path::new("target.bin");
    create_new_file(&dir, from)
        .and_then(|mut file| file.write_all(b"new bytes"))
        .expect("temp is created");
    FAIL_HARD_LINK_PERMISSION.with(|flag| flag.set(true));

    let error =
        publish_no_replace(&dir, from, &dir, to, false).expect_err("the denial is reported");

    assert_eq!(error.kind(), std::io::ErrorKind::PermissionDenied);
    assert!(!HARD_LINK_FALLBACK_USED.with(Cell::get));
    assert!(fs::metadata(base.join(to)).is_err(), "nothing is published");
    assert_eq!(fs::read(base.join(from)).expect("temp kept"), b"new bytes");
    let _ = fs::remove_dir_all(&base);
}

/// RED proof: when a rollback failed because the original path was
/// occupied, the entry lived only in the process-local index. A restore
/// after a restart returned `unknown entry` even though the record and the
/// staged file were still present. Green: the record written before the
/// move rebuilds the entry and restores it once the path is free.
#[test]
fn failed_rollback_restores_with_an_empty_process_index() {
    let _guard = STAGE_LOCK.lock().expect("stage lock");
    let base = std::env::temp_dir().join(format!("photrez-rollback-{}-", new_id()));
    fs::create_dir_all(&base).expect("test root is created");
    let base = fs::canonicalize(&base).expect("root canonicalizes");
    let target = base.join("target.ptz");
    fs::write(&target, b"original bytes").expect("original is written");
    let roots = std::slice::from_ref(&base);

    let id = stage(&target, "overwrite_file", roots).expect("stage succeeds");
    let metadata = base.join(QUARANTINE_DIR).join(format!("{id}.json"));
    assert!(metadata.is_file(), "recovery record exists before the move");

    // The write to the target failed and rollback could not publish the
    // staged original because another writer occupied its path.
    fs::write(&target, b"other writer").expect("other writer occupies the path");
    let refused = recover(&id, roots).expect_err("rollback is refused");
    assert_eq!(refused["error"]["code"], "output_exists");

    // A new process has no memory of the stage or the failed rollback.
    entries().lock().expect("index").clear();
    fs::remove_file(&target).expect("destination freed");

    let mut fields = serde_json::Map::new();
    fields.insert("entry_id".to_owned(), Value::from(id));
    let restored = execute("restore_quarantine", &fields, true, &[], roots);
    assert_eq!(
        restored["ok"], true,
        "restore works from the on-disk record"
    );
    assert_eq!(
        fs::read(&target).expect("original restored"),
        b"original bytes"
    );
    assert!(
        !metadata.exists(),
        "metadata is removed after a successful restore"
    );
    let _ = fs::remove_dir_all(&base);
}

/// RED proof: `dir.rename(&relative, &dir, &staged)` moved the whole
/// directory into quarantine and reported `deleted: true`. Green: a
/// non-regular entry is refused before staging and left untouched.
#[test]
fn stage_rejects_a_directory_before_renaming() {
    let _guard = STAGE_LOCK.lock().expect("stage lock");
    let base = std::env::temp_dir().join(format!("photrez-stage-dir-{}-", new_id()));
    let directory = base.join("subdir");
    fs::create_dir_all(&directory).expect("directory exists");
    fs::write(directory.join("child.ptz"), b"child bytes").expect("child exists");
    let base = fs::canonicalize(&base).expect("root canonicalizes");
    let directory = fs::canonicalize(&directory).expect("target canonicalizes");
    let roots = std::slice::from_ref(&base);

    let result = stage(&directory, "delete_file", roots);
    assert!(result.is_err(), "a directory is refused before staging");
    assert_eq!(result.unwrap_err()["error"]["code"], "invalid_input");
    assert!(directory.is_dir(), "directory was not moved");
    assert_eq!(
        fs::read(directory.join("child.ptz")).expect("child kept"),
        b"child bytes"
    );
    assert!(
        !base.join(QUARANTINE_DIR).exists(),
        "nothing was staged into quarantine"
    );
    let _ = fs::remove_dir_all(&base);
}

/// The restore-retry identity check must treat two hard links to one
/// file as the same file and a different occupant as a different file,
/// on every platform (dev+inode on Unix, volume serial + file index on
/// Windows through the SDK FILETIME layout).
#[cfg(any(unix, windows))]
#[test]
fn destination_names_staged_matches_hard_links_only() {
    let (_workspace, base, dir) = test_dir();
    fs::write(base.join("a.ptz"), b"bytes").expect("original");
    dir.hard_link(Path::new("a.ptz"), &dir, Path::new("link.ptz"))
        .expect("hard link");
    fs::write(base.join("other.ptz"), b"other bytes").expect("occupant");

    assert!(
        destination_names_staged(&dir, Path::new("link.ptz"), &dir, Path::new("a.ptz")),
        "two names for one file compare equal"
    );
    assert!(
        !destination_names_staged(&dir, Path::new("other.ptz"), &dir, Path::new("a.ptz")),
        "a different file is not the staged file"
    );
    let _ = fs::remove_dir_all(&base);
}

/// RED proof: `dir.rename(&relative, &dir, &staged)` moved a whole
/// directory, including its children, into quarantine. A directory
/// substituted after the regular-file check was swept away. Green: the
/// move-time re-check refuses it, and the directory stays at the source.
#[test]
fn stage_original_refuses_a_substituted_directory() {
    let _guard = STAGE_LOCK.lock().expect("stage lock");
    let _faults = Faults;
    let (_workspace, base, dir) = test_dir();
    let quarantine = Path::new(QUARANTINE_DIR);
    let source = Path::new("source.ptz");
    let staged = quarantine.join("staged.bin");
    dir.create_dir_all(quarantine).expect("quarantine dir");
    fs::write(base.join(source), b"original bytes").expect("source file");
    SUBSTITUTE_SOURCE_WITH_DIRECTORY.store(true, Ordering::SeqCst);

    assert!(
        stage_original(&dir, source, &dir, &staged).is_err(),
        "a directory substituted after the check is refused at move time"
    );
    assert!(base.join(source).is_dir(), "source directory is untouched");
    assert_eq!(
        fs::read(base.join(source).join("child.ptz")).expect("child kept"),
        b"child bytes"
    );
    assert!(
        !base.join(&staged).exists(),
        "nothing was staged into quarantine"
    );
    let _ = fs::remove_dir_all(&base);
}

/// An ordinary regular file must still stage through the single rename.
#[test]
fn stage_original_preserves_an_ordinary_file() {
    let _guard = STAGE_LOCK.lock().expect("stage lock");
    let (_workspace, base, dir) = test_dir();
    let quarantine = Path::new(QUARANTINE_DIR);
    let source = Path::new("source.ptz");
    let staged = quarantine.join("staged.bin");
    dir.create_dir_all(quarantine).expect("quarantine dir");
    fs::write(base.join(source), b"original bytes").expect("source file");

    stage_original(&dir, source, &dir, &staged).expect("regular file stages");
    assert_eq!(
        fs::read(base.join(&staged)).expect("staged bytes"),
        b"original bytes"
    );
    assert!(!base.join(source).exists(), "original was moved");
    let _ = fs::remove_dir_all(&base);
}

/// RED proof: the old `stage_move` reserved an empty `.bin` at the final
/// name before moving the original. A stop between those steps left a
/// valid sidecar next to an empty staged file, so restore published empty
/// bytes. Green: the staged name never appears until the full bytes move.
#[test]
fn interrupted_stage_leaves_no_empty_staged_file() {
    let _guard = STAGE_LOCK.lock().expect("stage lock");
    FAIL_STAGE_BEFORE_MOVE.store(true, Ordering::SeqCst);
    let (_workspace, base, _dir) = test_dir();
    let target = base.join("target.ptz");
    fs::write(&target, b"original bytes").expect("original file");
    let roots = std::slice::from_ref(&base);
    let id = "interrupted";

    let mut ids = std::iter::once(id.to_owned());
    let result = stage_with_id(&target, "delete_file", roots, || {
        ids.next().expect("next id")
    });
    assert!(result.is_err(), "the interruption is reported");
    assert_eq!(
        fs::read(&target).expect("original still in place"),
        b"original bytes",
        "the original never moved"
    );
    assert!(
        !base.join(QUARANTINE_DIR).join(format!("{id}.bin")).exists(),
        "no empty placeholder was left at the staged name"
    );
    assert!(
        !base
            .join(QUARANTINE_DIR)
            .join(format!("{id}.json"))
            .exists(),
        "this call's sidecar was cleaned up"
    );
    let _ = fs::remove_dir_all(&base);
}

/// RED: a directory sync failure after the move returned a plain error
/// without the id, so the staged bytes could not be restored. GREEN: the
/// error names the entry and restore_quarantine still finds it.
#[test]
fn a_sync_failure_after_staging_names_the_recovery_entry() {
    let _guard = STAGE_LOCK.lock().expect("stage lock");
    FAIL_STAGE_SYNC.store(true, Ordering::SeqCst);
    let (_workspace, base, _dir) = test_dir();
    let target = base.join("target.ptz");
    fs::write(&target, b"original bytes").expect("original file");
    let roots = std::slice::from_ref(&base);
    let id = "sync-failure";

    let mut ids = std::iter::once(id.to_owned());
    let rejected = stage_with_id(&target, "delete_file", roots, || {
        ids.next().expect("next id")
    })
    .expect_err("the injected sync failure rejects the stage");
    assert_eq!(rejected["error"]["code"], "recovery_failed");
    assert_eq!(rejected["error"]["entry_id"], id);
    assert!(!target.exists(), "the original moved into quarantine");

    recover(id, roots).expect("the reported entry restores");
    assert_eq!(
        fs::read(&target).expect("restored bytes"),
        b"original bytes"
    );
}

/// RED proof: the old sync opened the pathname directly. On Unix that
/// accepts a substituted FIFO and blocks until a writer appears, after the
/// confirmation token is already spent. Green: the directory-only open
/// rejects a non-directory instead of waiting on it.
#[cfg(unix)]
#[test]
fn directory_sync_refuses_a_substituted_regular_file() {
    let (_workspace, base, _dir) = test_dir();
    let substitute = base.join("not-a-directory");
    fs::write(&substitute, b"not a directory").expect("substitute file");
    assert!(
        std::fs::File::open(&substitute).is_ok(),
        "the old pathname open accepted this entry"
    );
    assert!(
        open_directory_for_sync(&substitute).is_err(),
        "a regular file is not a directory to sync"
    );
}

/// A truly empty source is still a regular file. Staging must not add a
/// size gate, so zero bytes survive a quarantine round trip.
#[test]
fn an_empty_original_stages_and_restores() {
    let _guard = STAGE_LOCK.lock().expect("stage lock");
    let (_workspace, base, _dir) = test_dir();
    let target = base.join("empty.ptz");
    fs::write(&target, b"").expect("empty original");
    let roots = std::slice::from_ref(&base);
    let id = stage(&target, "delete_file", roots).expect("empty file stages");
    assert_eq!(
        fs::read(base.join(QUARANTINE_DIR).join(format!("{id}.bin"))).expect("staged file"),
        Vec::<u8>::new(),
        "empty original is staged without a size gate"
    );
    let mut fields = serde_json::Map::new();
    fields.insert("entry_id".to_owned(), Value::from(id));
    let restored = execute("restore_quarantine", &fields, true, &[], roots);
    assert_eq!(restored["ok"], true, "restore succeeds");
    assert_eq!(
        fs::read(&target).expect("restored empty file"),
        Vec::<u8>::new(),
        "empty bytes are restored"
    );
    let _ = fs::remove_dir_all(&base);
}

/// RED proof: a copy failure returned `invalid_input ("cannot read
/// source")`, hiding that the write may have failed and that the spent
/// token cannot be replayed. Green: `copy_failed` names both directions,
/// states the target is unchanged, and asks for a fresh token.
#[test]
fn copy_failure_reports_copy_failed_and_requires_a_new_token() {
    let _guard = STAGE_LOCK.lock().expect("stage lock");
    let _faults = Faults;
    FAIL_SOURCE_COPY.store(true, Ordering::SeqCst);
    let base = std::env::temp_dir().join(format!("photrez-copy-code-{}-", new_id()));
    let read_root = base.join("read");
    let write_root = base.join("write");
    fs::create_dir_all(&read_root).expect("read root");
    fs::create_dir_all(&write_root).expect("write root");
    let read_root = fs::canonicalize(read_root).expect("canonical read root");
    let write_root = fs::canonicalize(write_root).expect("canonical write root");
    let source = read_root.join("source.ptz");
    let target = write_root.join("target.ptz");
    fs::write(&source, vec![3u8; 4096]).expect("source");
    fs::write(&target, b"old bytes").expect("target");

    let mut prepare = serde_json::Map::new();
    prepare.insert("operation".to_owned(), Value::from("overwrite_file"));
    prepare.insert(
        "path".to_owned(),
        Value::from(target.to_string_lossy().to_string()),
    );
    let prepared = execute(
        "prepare_destructive",
        &prepare,
        true,
        std::slice::from_ref(&read_root),
        std::slice::from_ref(&write_root),
    );
    let token = prepared["result"]["confirmation_token"]
        .as_str()
        .expect("token")
        .to_owned();
    let mut call = serde_json::Map::new();
    call.insert(
        "source".to_owned(),
        Value::from(source.to_string_lossy().to_string()),
    );
    call.insert(
        "path".to_owned(),
        Value::from(target.to_string_lossy().to_string()),
    );
    call.insert("confirmation_token".to_owned(), Value::from(token));

    let result = execute(
        "overwrite_file",
        &call,
        true,
        std::slice::from_ref(&read_root),
        std::slice::from_ref(&write_root),
    );
    assert_ne!(result["ok"], true, "copy failure is reported");
    assert_eq!(result["error"]["code"], "copy_failed");
    assert!(
        !FAIL_SOURCE_COPY.load(Ordering::SeqCst),
        "the copy consumed the injected fault"
    );
    let message = result["error"]["message"].as_str().expect("message");
    assert!(
        message.contains("copy source to target"),
        "read or write is named"
    );
    let action = result["error"]["next_action"]
        .as_str()
        .expect("next action");
    assert!(
        action.contains("target is unchanged"),
        "target state is stated"
    );
    assert!(
        action.contains("new confirmation token"),
        "a fresh token is required"
    );
    assert_eq!(fs::read(&target).expect("target kept"), b"old bytes");

    let replay = execute(
        "overwrite_file",
        &call,
        true,
        std::slice::from_ref(&read_root),
        std::slice::from_ref(&write_root),
    );
    assert_eq!(
        replay["error"]["code"], "confirmation_replay",
        "the spent token cannot be replayed"
    );
    let _ = fs::remove_dir_all(&base);
}

/// RED proof: `publish_no_replace` returned `remove_file(from)`, so a
/// cleanup failure after the hard link was live reported `write_failed`
/// although the destination was visible and rollback refused an occupied
/// target. Green: a live destination is always a success.
#[test]
fn publish_cleanup_failure_still_reports_success() {
    let _guard = STAGE_LOCK.lock().expect("stage lock");
    FAIL_PUBLISH_CLEANUP.store(true, Ordering::SeqCst);
    let (_workspace, base, dir) = test_dir();
    let from = Path::new("new.bin");
    let to = Path::new("target.bin");
    create_new_file(&dir, from)
        .and_then(|mut file| file.write_all(b"new bytes"))
        .expect("temp created");

    assert!(matches!(
        publish_no_replace(&dir, from, &dir, to, false)
            .expect("publication succeeds despite cleanup failure"),
        Publish::Durable
    ));
    assert_eq!(fs::read(base.join(to)).expect("published"), b"new bytes");
    assert!(base.join(from).exists(), "uncleaned source temp remains");
    let _ = fs::remove_dir_all(&base);
}

/// RED proof: publish_no_replace succeeded although staged-name cleanup
/// failed; recover dropped the metadata and index, leaving an unrecorded
/// extra hard link. GREEN: the record stays until the staged name is gone,
/// and a retry finishes the linked restore (sync + cleanup) instead of
/// republishing or refusing its own link as an occupant.
#[test]
fn restore_keeps_the_record_when_staged_cleanup_fails() {
    let _guard = STAGE_LOCK.lock().expect("stage lock");
    FAIL_PUBLISH_CLEANUP.store(true, Ordering::SeqCst);
    let (_workspace, base, _dir) = test_dir();
    let target = base.join("target.ptz");
    fs::write(&target, b"original bytes").expect("target exists");
    let roots = std::slice::from_ref(&base);
    let id = stage(&target, "delete_file", roots).expect("stage succeeds");
    let staged = base.join(QUARANTINE_DIR).join(format!("{id}.bin"));
    let metadata = base.join(QUARANTINE_DIR).join(format!("{id}.json"));

    let restored = recover(&id, roots).expect("restore succeeds");
    assert_eq!(
        fs::read(restored).expect("restored bytes"),
        b"original bytes"
    );
    assert!(staged.is_file(), "uncleaned staged link remains");
    assert!(metadata.is_file(), "recovery record is kept");
    assert!(
        entries().lock().expect("index").contains_key(&id),
        "entry stays indexed"
    );

    let retry = recover(&id, roots).expect("retry finishes the linked restore");
    assert_eq!(retry, target);
    assert!(!staged.exists(), "staged link cleaned by the retry");
    assert!(!metadata.exists(), "record cleaned by the retry");
    assert!(
        !entries().lock().expect("index").contains_key(&id),
        "entry dropped by the retry"
    );
    let _ = fs::remove_dir_all(&base);
}

/// Successful destructive calls report a committed state and the recovery
/// id, so a caller interrupted later still has the id restore needs.
#[test]
fn overwrite_success_reports_committed_state_and_recovery_id() {
    let _guard = STAGE_LOCK.lock().expect("stage lock");
    let base = std::env::temp_dir().join(format!("photrez-commit-{}-", new_id()));
    let read_root = base.join("read");
    let write_root = base.join("write");
    fs::create_dir_all(&read_root).expect("read root");
    fs::create_dir_all(&write_root).expect("write root");
    let read_root = fs::canonicalize(read_root).expect("canonical read root");
    let write_root = fs::canonicalize(write_root).expect("canonical write root");
    let source = read_root.join("source.ptz");
    let target = write_root.join("target.ptz");
    fs::write(&source, b"new bytes").expect("source");
    fs::write(&target, b"old bytes").expect("target");

    let mut prepare = serde_json::Map::new();
    prepare.insert("operation".to_owned(), Value::from("overwrite_file"));
    prepare.insert(
        "path".to_owned(),
        Value::from(target.to_string_lossy().to_string()),
    );
    let prepared = execute(
        "prepare_destructive",
        &prepare,
        true,
        std::slice::from_ref(&read_root),
        std::slice::from_ref(&write_root),
    );
    let token = prepared["result"]["confirmation_token"]
        .as_str()
        .expect("token")
        .to_owned();
    let mut call = serde_json::Map::new();
    call.insert(
        "source".to_owned(),
        Value::from(source.to_string_lossy().to_string()),
    );
    call.insert(
        "path".to_owned(),
        Value::from(target.to_string_lossy().to_string()),
    );
    call.insert("confirmation_token".to_owned(), Value::from(token));

    let result = execute(
        "overwrite_file",
        &call,
        true,
        std::slice::from_ref(&read_root),
        std::slice::from_ref(&write_root),
    );
    assert_eq!(result["ok"], true, "overwrite succeeds: {result}");
    assert_eq!(result["result"]["overwritten"], true);
    assert_eq!(result["result"]["committed"], true);
    let id = result["result"]["entry_id"].as_str().expect("recovery id");
    assert!(!id.is_empty(), "recovery id is reported");
    assert!(
        write_root
            .join(QUARANTINE_DIR)
            .join(format!("{id}.json"))
            .is_file(),
        "recovery record exists for the reported id"
    );
    let _ = fs::remove_dir_all(&base);
}

/// RED proof: a plain `dir.rename` replaced an occupied staging path and
/// destroyed the bytes published there. Green: the pre-check reports the
/// collision, and both entries survive.
#[test]
fn stage_original_refuses_an_occupied_staging_destination() {
    let (_workspace, base, dir) = test_dir();
    let quarantine = Path::new(QUARANTINE_DIR);
    let source = Path::new("source.ptz");
    let staged = quarantine.join("staged.bin");
    dir.create_dir_all(quarantine).expect("quarantine dir");
    fs::write(base.join(source), b"original bytes").expect("source file");
    fs::write(base.join(&staged), b"other writer").expect("occupied destination");

    assert!(
        stage_original(&dir, source, &dir, &staged).is_err(),
        "occupied staging destination is refused"
    );
    assert_eq!(
        fs::read(base.join(source)).expect("original kept"),
        b"original bytes"
    );
    assert_eq!(
        fs::read(base.join(&staged)).expect("published bytes kept"),
        b"other writer"
    );
    let _ = fs::remove_dir_all(&base);
}

/// RED proof: `create_recovery_record` created a new sidecar beside an
/// orphaned `.bin`, so the record named one original while restore would
/// publish bytes staged by another call. Green: the id with orphaned bytes
/// is refused, a fresh id is used, and the orphan keeps its bytes.
#[test]
fn recovery_record_skips_an_id_with_orphaned_staged_bytes() {
    let _guard = STAGE_LOCK.lock().expect("stage lock");
    let base = std::env::temp_dir().join(format!("photrez-bin-{}-", new_id()));
    fs::create_dir_all(&base).expect("test root");
    let base = fs::canonicalize(base).expect("canonical root");
    let target = base.join("target.ptz");
    fs::write(&target, b"original bytes").expect("original file");
    let roots = std::slice::from_ref(&base);
    let quarantine = Path::new(QUARANTINE_DIR);
    let dir = Dir::open_ambient_dir(&base, ambient_authority()).expect("dir handle");
    secure_private_dir(&dir, &base, QUARANTINE_DIR, true).expect("secure quarantine");
    let id = "occupied-bin";
    let fresh = "fresh-bin";
    let staged = quarantine.join(format!("{id}.bin"));
    fs::write(base.join(&staged), b"pre-existing").expect("orphaned staged bytes");

    let ids = [id.to_owned(), fresh.to_owned()];
    let mut generator = ids.into_iter();
    let used = stage_with_id(&target, "delete_file", roots, || {
        generator.next().expect("next id")
    })
    .expect("staging retries with a fresh id");
    assert_eq!(used, fresh);
    assert_eq!(
        fs::read(base.join(&staged)).expect("orphan kept"),
        b"pre-existing"
    );
    assert!(
        !base.join(quarantine.join(format!("{id}.json"))).exists(),
        "no sidecar was paired with the orphan"
    );
    assert_eq!(
        fs::read(base.join(quarantine.join(format!("{fresh}.bin")))).expect("fresh staged bytes"),
        b"original bytes"
    );
    assert!(!target.exists(), "the original moved under the fresh id");
    entries().lock().expect("index").remove(&used);
    let _ = fs::remove_dir_all(&base);
}

/// RED proof: `create_new_file(...).and_then(write_all)` chained creation
/// and writing, so a write failure left the empty record behind and a retry
/// under the same token was refused as a collision. Green: creation errors
/// leave an occupied path untouched, and a write failure removes only the
/// record this call created.
#[test]
fn store_token_separates_creation_from_writing() {
    // The process-wide FAIL_TOKEN_WRITE flag must not be consumed by a
    // parallel `prepare_destructive` call. Serialize with those tests.
    let _guard = STAGE_LOCK.lock().expect("stage lock");
    let (_workspace, base, dir) = test_dir();
    let token = "test-token";
    let name = PathBuf::from(token_name(token).expect("token name"));
    let path = base.join("target.ptz");
    fs::write(&path, b"old bytes").expect("path exists");
    secure_private_dir(&dir, &base, TOKEN_DIR, true).expect("secure token dir");
    let record = base.join(TOKEN_DIR).join(&name);

    fs::write(&record, b"existing").expect("another call owns the name");
    assert!(
        store_token(&base, token, "delete_file", &path).is_err(),
        "exclusive-create collision is reported"
    );
    assert_eq!(
        fs::read(&record).expect("existing record kept"),
        b"existing"
    );

    fs::remove_file(&record).expect("free the name");
    FAIL_TOKEN_WRITE.store(true, Ordering::SeqCst);
    assert!(
        store_token(&base, token, "delete_file", &path).is_err(),
        "write failure is reported"
    );
    assert!(
        !record.exists(),
        "only the record from this call is removed"
    );

    store_token(&base, token, "delete_file", &path).expect("retry succeeds");
    assert!(record.is_file(), "token record is published on retry");
    let _ = fs::remove_dir_all(&base);
}

/// The token directory holds the confirmation gate. Another principal that
/// can read or replace a record defeats the gate, so the directory must be
/// private to the owner that owns the write root.
#[cfg(unix)]
#[test]
fn token_directory_is_owner_only() {
    use std::os::unix::fs::PermissionsExt;
    let _guard = STAGE_LOCK.lock().expect("stage lock");
    let (_workspace, base, _dir) = test_dir();
    let path = base.join("target.ptz");
    fs::write(&path, b"old bytes").expect("path exists");
    store_token(&base, "owner-only", "delete_file", &path).expect("store token");
    let mode = fs::metadata(base.join(TOKEN_DIR))
        .expect("token directory")
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o700, "token records are private to the owner");
    let _ = fs::remove_dir_all(&base);
}

/// RED proof: `Dir::open_dir` followed a symlink at `.photrez-quarantine`,
/// so a cold restore cleared the linked project directory's access ACL and
/// set it to `0700` before checking whether the requested record existed.
/// Green: the final component is opened without following it, so the target
/// keeps its mode and the record is not accepted.
#[cfg(unix)]
#[test]
fn quarantine_symlink_is_not_followed() {
    use std::os::unix::fs::PermissionsExt;
    let _guard = STAGE_LOCK.lock().expect("stage lock");
    let (_workspace, base, _dir) = test_dir();
    let project = base.join("project");
    fs::create_dir_all(&project).expect("project dir");
    fs::set_permissions(&project, fs::Permissions::from_mode(0o755)).expect("project mode");
    std::os::unix::fs::symlink(&project, base.join(QUARANTINE_DIR)).expect("symlink");
    let missing = recover("missing-entry", std::slice::from_ref(&base));
    assert!(
        missing.is_err(),
        "a linked quarantine is not a recovery source"
    );
    let mode = fs::metadata(&project)
        .expect("project metadata")
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o755, "the symlink target must keep its mode");
    let _ = fs::remove_dir_all(&base);
}

/// RED proof: a FIFO at a reserved working name opened for reading and
/// stalled destructive dispatch until a writer appeared. Green: the handle
/// requires a directory, so the FIFO is refused without waiting. The open
/// runs on its own thread with a bounded wait, so a blocking open fails the
/// test instead of hanging it, and an ordinary directory proves the same
/// call still succeeds.
#[cfg(unix)]
#[test]
fn a_fifo_at_a_working_directory_name_is_refused_without_waiting() {
    use std::time::Duration;

    let (_workspace, base, dir) = test_dir();
    crate::unix_policy::create_fifo(&dir, QUARANTINE_DIR).expect("plant a fifo");
    let reader = dir.try_clone().expect("clone root handle");
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = sender.send(open_dir_nofollow(&reader, QUARANTINE_DIR).is_err());
    });
    let outcome = receiver.recv_timeout(Duration::from_secs(2));
    assert_eq!(outcome, Ok(true), "a fifo is refused without waiting");
    fs::create_dir(base.join("ordinary")).expect("ordinary directory");
    assert!(
        open_dir_nofollow(&dir, "ordinary").is_ok(),
        "an ordinary directory still opens"
    );
    let _ = fs::remove_dir_all(&base);
}

/// RED proof: after the reserved quarantine directory was renamed, the
/// cached handle absorbed the next stage, so a restart could not find that
/// record. Green: the reserved name is re-checked, so a new stage lands in
/// the directory a restart reads.
#[cfg(unix)]
#[test]
fn a_renamed_quarantine_directory_does_not_absorb_new_stages() {
    let _guard = STAGE_LOCK.lock().expect("stage lock");
    let (_workspace, base, _dir) = test_dir();
    let first = base.join("first.ptz");
    let second = base.join("second.ptz");
    fs::write(&first, b"first bytes").expect("first file");
    fs::write(&second, b"second bytes").expect("second file");
    let roots = std::slice::from_ref(&base);
    let first_id = stage(&first, "delete_file", roots).expect("first stage");
    assert!(
        base.join(QUARANTINE_DIR)
            .join(format!("{first_id}.bin"))
            .exists(),
        "the first stage is under the reserved name"
    );
    let retired = base.join(".photrez-quarantine-old");
    fs::rename(base.join(QUARANTINE_DIR), &retired).expect("rename the reserved directory");
    let second_id = stage(&second, "delete_file", roots).expect("second stage");
    assert!(
        base.join(QUARANTINE_DIR)
            .join(format!("{second_id}.bin"))
            .exists(),
        "a new stage must land under the reserved name"
    );
    assert!(
        !retired.join(format!("{second_id}.bin")).exists(),
        "a new stage must not join the retired directory"
    );
    let _ = fs::remove_dir_all(&base);
}

/// RED proof: a file the agent could stage but not link back was accepted,
/// so its recovery id could never return the bytes. Green: the restore
/// capability of the actual file is proved before the original moves.
#[test]
fn a_denied_restore_probe_refuses_to_stage() {
    let _guard = STAGE_LOCK.lock().expect("stage lock");
    let _faults = Faults;
    let (_workspace, base, _dir) = test_dir();
    let path = base.join("target.ptz");
    fs::write(&path, b"old bytes").expect("path exists");
    FAIL_RESTORE_PROBE.store(true, Ordering::SeqCst);
    let refused = stage(&path, "delete_file", std::slice::from_ref(&base))
        .expect_err("a denied restore probe must refuse the stage");
    let message = refused["error"]["message"].as_str().expect("error message");
    assert!(
        message.contains("cannot restore the file after staging"),
        "unexpected message: {message}"
    );
    assert!(path.exists(), "the original must stay in place");
    let _ = fs::remove_dir_all(&base);
}

/// RED proof: a privileged agent adopted a write root owned by another
/// principal because the working directory matched the root owner. Green:
/// the root, the directory, and every record are compared with the agent's
/// effective uid.
#[cfg(unix)]
#[test]
fn a_foreign_write_root_and_record_are_refused() {
    use crate::unix_policy::FORCED_UID;
    let _guard = STAGE_LOCK.lock().expect("stage lock");
    let (_workspace, base, dir) = test_dir();
    let path = base.join("target.ptz");
    fs::write(&path, b"old bytes").expect("path exists");
    let uid = crate::unix_policy::effective_uid();
    FORCED_UID.store(uid.wrapping_add(1).max(1), Ordering::SeqCst);
    let refused = token_dir_handle(&base, true);
    let record = fs::File::open(&path).expect("target handle");
    let record_refused = entry_owner_matches(&dir, &record);
    FORCED_UID.store(0, Ordering::SeqCst);
    assert!(refused.is_err(), "a foreign write root must be refused");
    assert!(
        !record_refused.expect("owner check"),
        "a record from another account is not evidence"
    );
    let _ = fs::remove_dir_all(&base);
}

/// Windows has no mode bits. The working directories must carry a
/// protected DACL instead, so a record cannot be replaced by another
/// principal through an inherited grant.
#[cfg(windows)]
#[test]
fn working_directories_have_a_protected_dacl() {
    let _guard = STAGE_LOCK.lock().expect("stage lock");
    let (_workspace, base, _dir) = test_dir();
    let path = base.join("target.ptz");
    fs::write(&path, b"old bytes").expect("path exists");
    store_token(&base, "dacl", "delete_file", &path).expect("store token");
    stage(&path, "delete_file", std::slice::from_ref(&base)).expect("stage target");
    assert!(
        replacement_dacl::dacl_is_protected(&base.join(TOKEN_DIR)).expect("token dacl"),
        "token directory must not inherit access"
    );
    assert!(
        replacement_dacl::dacl_is_protected(&base.join(QUARANTINE_DIR)).expect("quarantine dacl"),
        "quarantine directory must not inherit access"
    );
    let _ = fs::remove_dir_all(&base);
}

/// RED before fix: a cold `secure_private_dir` call re-set the
/// quarantine DACL, and Windows propagated its inheritable ACE into
/// the staged original, replacing the inherited ACEs it carried in.
/// GREEN: an existing directory is only verified, so the staged
/// file's DACL bytes are unchanged across a cold access.
#[cfg(windows)]
#[test]
fn securing_an_existing_quarantine_leaves_staged_dacls_unchanged() {
    let _guard = STAGE_LOCK.lock().expect("stage lock");
    let (_workspace, base, dir) = test_dir();
    secure_private_dir(&dir, &base, QUARANTINE_DIR, true).expect("create quarantine");
    let outside = base.join("orig.ptz");
    fs::write(&outside, b"original bytes").expect("outside original");
    let staged = base.join(QUARANTINE_DIR).join("staged.bin");
    fs::rename(&outside, &staged).expect("move into quarantine");
    let before = replacement_dacl::dacl_bytes(&staged).expect("dacl before");

    secure_private_dir(&dir, &base, QUARANTINE_DIR, false).expect("verify quarantine");

    let after = replacement_dacl::dacl_bytes(&staged).expect("dacl after");
    assert_eq!(
        before, after,
        "securing must not propagate into staged entries"
    );
    let _ = fs::remove_dir_all(&base);
}

/// RED proof: `create_new_file(...).and_then(write_all)` treated an
/// exclusive-create collision as a write failure and deleted the colliding
/// sidecar, destroying another call's recovery record. Green: a collision
/// is retried with a fresh id and the prior record stays loadable.
#[test]
fn recovery_record_collision_retries_and_keeps_the_prior_entry_loadable() {
    let _guard = STAGE_LOCK.lock().expect("stage lock");
    let base = std::env::temp_dir().join(format!("photrez-collide-{}-", new_id()));
    fs::create_dir_all(&base).expect("test root");
    let base = fs::canonicalize(&base).expect("canonical root");
    let original = base.join("original.ptz");
    let roots = std::slice::from_ref(&base);
    let quarantine = Path::new(QUARANTINE_DIR);
    let dir = Dir::open_ambient_dir(&base, ambient_authority()).expect("dir handle");
    let quarantine_dir =
        secure_private_dir(&dir, &base, QUARANTINE_DIR, true).expect("secure quarantine");

    // A record from an earlier stage, with its staged bytes still present.
    let prior = "prior-entry";
    let prior_json = quarantine.join(format!("{prior}.json"));
    fs::write(
        base.join(quarantine.join(format!("{prior}.bin"))),
        b"staged bytes",
    )
    .expect("prior staged bytes");
    let prior_bytes = serde_json::to_vec(&json!({
        "entry_id": prior,
        "original": original.to_str().expect("utf8 path"),
        "operation": "delete_file",
    }))
    .expect("prior metadata");
    fs::write(base.join(&prior_json), &prior_bytes).expect("prior metadata written");

    // The first generated id collides with that record; the second is fresh.
    let ids = [prior.to_owned(), "fresh-entry".to_owned()];
    let mut generator = ids.into_iter();
    let (id, _, _) = create_recovery_record(&quarantine_dir, "other.ptz", "delete_file", || {
        generator.next().expect("next id")
    })
    .expect("retry with a fresh id");
    assert_eq!(id, "fresh-entry");
    assert_eq!(
        fs::read(base.join(&prior_json)).expect("prior record kept"),
        prior_bytes
    );

    // A restart has no in-memory index; load_entry still finds the record.
    let loaded = load_entry(prior, roots).expect("prior record still loadable");
    assert_eq!(loaded.original, original);
    let _ = fs::remove_dir_all(&base);
}

/// A failed destination sync must leave the staged link and the recovery
/// record in place, so the entry stays discoverable instead of vanishing.
/// Directory flushes are Unix-only; on Windows the publication has no
/// post-link step that can fail.
#[cfg(unix)]
#[test]
fn restore_keeps_the_recovery_entry_when_the_publication_sync_fails() {
    let _guard = STAGE_LOCK.lock().expect("stage lock");
    let _faults = Faults;
    let base = std::env::temp_dir().join(format!("photrez-restore-sync-{}", new_id()));
    fs::create_dir_all(&base).expect("base exists");
    let root = fs::canonicalize(&base).expect("root canonicalizes");
    let target = root.join("target.ptz");
    fs::write(&target, b"original bytes").expect("target exists");
    let roots = std::slice::from_ref(&root);
    let id = stage(&target, "delete_file", roots).expect("stage succeeds");
    let staged = root.join(QUARANTINE_DIR).join(format!("{id}.bin"));
    let metadata = root.join(QUARANTINE_DIR).join(format!("{id}.json"));

    FAIL_PUBLISH_SYNC.store(true, Ordering::SeqCst);
    let failed = recover(&id, roots).expect_err("a failed sync is reported");
    let retained = staged.is_file() && metadata.is_file();
    let published_bytes = fs::read(&target).expect("the restored name exists");

    // The retry completes the restore without relinking: the name still
    // refers to the staged file, so only the sync is retried, then the
    // staged link and record are cleaned up.
    let retried = recover(&id, roots);
    let restored_bytes = fs::read(&target).expect("restored bytes");
    let consumed = !staged.exists() && !metadata.exists();
    let _ = fs::remove_dir_all(&base);

    assert_eq!(failed["error"]["code"], "restored_not_durable");
    assert_eq!(failed["error"]["entry_id"], id.as_str());
    assert!(retained, "a failed sync keeps the staged link and record");
    assert_eq!(published_bytes, b"original bytes");
    assert_eq!(retried.expect("the retry finishes the restore"), target);
    assert_eq!(restored_bytes, b"original bytes");
    assert!(consumed, "the retry consumes the staged link and record");
}

/// RED proof: the old cleanup deleted the colliding sidecar on any error,
/// so a retry after a collision destroyed another call's record. Green: the
/// collision is retried, and a later write failure removes only the fresh
/// sidecar created by this call.
#[test]
fn recovery_record_write_failure_removes_only_its_own_sidecar() {
    let _guard = STAGE_LOCK.lock().expect("stage lock");
    let (_workspace, base, dir) = test_dir();
    let quarantine = Path::new(QUARANTINE_DIR);
    dir.create_dir_all(quarantine).expect("quarantine dir");
    let quarantine_dir = dir.open_dir(quarantine).expect("quarantine handle");
    let kept = "kept-entry";
    fs::write(
        base.join(quarantine.join(format!("{kept}.json"))),
        b"keep me",
    )
    .expect("unrelated record");

    FAIL_RECORD_WRITE.store(true, Ordering::SeqCst);
    // The first id collides with the unrelated record; the retry is the
    // one whose write fails and whose sidecar must be cleaned up.
    let ids = [kept.to_owned(), "failed-entry".to_owned()];
    let mut generator = ids.into_iter();
    let result = create_recovery_record(&quarantine_dir, "original.ptz", "delete_file", || {
        generator.next().expect("next id")
    });
    assert!(result.is_err(), "write failure is reported");
    assert!(
        !base.join(quarantine.join("failed-entry.json")).exists(),
        "own sidecar was removed"
    );
    assert_eq!(
        fs::read(base.join(quarantine.join(format!("{kept}.json")))).expect("kept"),
        b"keep me"
    );
    let _ = fs::remove_dir_all(&base);
}

/// RED proof: `fs::read(&source)` reopened the canonical pathname with
/// ambient authority, so a symlink swapped in afterwards read bytes from
/// outside the read root. Green: the retained handle refuses the symlink.
#[cfg(unix)]
#[test]
fn source_read_uses_the_read_root_handle() {
    use std::io::Read;

    let base = std::env::temp_dir().join(format!("photrez-source-{}-", new_id()));
    let root = base.join("read-root");
    let outside = base.join("outside.ptz");
    fs::create_dir_all(&root).expect("read root");
    fs::write(&outside, b"secret").expect("outside file");
    let root = fs::canonicalize(root).expect("canonical root");
    let dir = Dir::open_ambient_dir(&root, ambient_authority()).expect("root handle");
    let plain = Path::new("plain.ptz");
    fs::write(root.join(plain), b"inside").expect("source exists");
    let mut source = read_authorized_source(&dir, plain).expect("plain file opens");
    let mut bytes = Vec::new();
    source.read_to_end(&mut bytes).expect("plain file streams");
    assert_eq!(bytes, b"inside");
    let link = Path::new("link.ptz");
    std::os::unix::fs::symlink(&outside, root.join(link)).expect("symlink created");
    assert!(
        read_authorized_source(&dir, link).is_err(),
        "symlink swapped after validation is refused"
    );
    let _ = fs::remove_dir_all(&base);
}

/// RED proof: `dir.open` blocked on a pipe substituted for a validated
/// source, so an overwrite could hang until a writer appeared. Green: the
/// non-blocking open returns at once and the opened handle is refused
/// because it is not a regular file.
#[cfg(unix)]
#[test]
fn source_open_is_non_blocking() {
    use std::time::Duration;

    let (_workspace, base, dir) = test_dir();
    let pipe = Path::new("pipe.ptz");
    let status = std::process::Command::new("mkfifo")
        .arg(base.join(pipe))
        .status()
        .expect("mkfifo is available");
    assert!(status.success(), "pipe was created");
    let reader = dir.try_clone().expect("clone root handle");
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let outcome = open_source_nonblocking(&reader, pipe)
            .and_then(|file| file.metadata().map(|kind| kind.file_type().is_file()));
        let _ = sender.send(outcome);
    });
    let outcome = receiver.recv_timeout(Duration::from_secs(2));
    assert!(outcome.is_ok(), "open did not block on the pipe");
    assert!(
        !outcome.expect("open returned").expect("pipe opened"),
        "opened pipe is not a regular file"
    );
    assert!(
        read_authorized_source(&dir, pipe).is_err(),
        "overwrite source is refused"
    );
    let _ = fs::remove_dir_all(&base);
}

/// RED proof: the in-memory `TOKENS` map died with `prepare-destructive`,
/// so a later CLI process returned `confirmation_replay`. Green: the token
/// is loaded from quarantine and consumed exactly once.
#[test]
fn confirmation_token_survives_a_new_process_and_is_single_use() {
    let _guard = STAGE_LOCK.lock().expect("stage lock");
    let base = std::env::temp_dir().join(format!("photrez-token-{}-", new_id()));
    let read_root = base.join("read");
    let write_root = base.join("write");
    fs::create_dir_all(&read_root).expect("read root");
    fs::create_dir_all(&write_root).expect("write root");
    let read_root = fs::canonicalize(read_root).expect("canonical read root");
    let write_root = fs::canonicalize(write_root).expect("canonical write root");
    let target = write_root.join("target.ptz");
    fs::write(&target, b"old bytes").expect("target exists");
    let source = read_root.join("source.ptz");
    fs::write(&source, b"new bytes").expect("source exists");
    let roots = (
        std::slice::from_ref(&read_root),
        std::slice::from_ref(&write_root),
    );

    let mut fields = serde_json::Map::new();
    fields.insert("operation".to_owned(), Value::from("delete_file"));
    fields.insert(
        "path".to_owned(),
        Value::from(target.to_string_lossy().to_string()),
    );
    let prepared = execute("prepare_destructive", &fields, true, roots.0, roots.1);
    assert_eq!(prepared["ok"], true, "prepare succeeds");
    let token = prepared["result"]["confirmation_token"]
        .as_str()
        .expect("token")
        .to_owned();

    // A new process has no memory of the prepare call.
    let mut call = serde_json::Map::new();
    call.insert(
        "path".to_owned(),
        Value::from(target.to_string_lossy().to_string()),
    );
    call.insert("confirmation_token".to_owned(), Value::from(token));
    let deleted = execute("delete_file", &call, true, roots.0, roots.1);
    assert_eq!(deleted["ok"], true, "token works after restart");
    assert_eq!(deleted["result"]["deleted"], true);
    let replay = execute("delete_file", &call, true, roots.0, roots.1);
    assert_eq!(
        replay["error"]["code"], "confirmation_replay",
        "token is single use"
    );
    assert!(!target.exists(), "target stays deleted");
    let _ = fs::remove_dir_all(&base);
}

/// RED proof: `consume` released the `.used` claim even when removing the
/// token record failed, so a retry could claim the token a second time.
/// Green: a finalize failure keeps both the claim and the record.
#[test]
fn consume_keeps_the_claim_when_finalizing_fails() {
    let _guard = STAGE_LOCK.lock().expect("stage lock");
    let base = std::env::temp_dir().join(format!("photrez-finalize-{}-", new_id()));
    let root = base.join("write");
    fs::create_dir_all(&root).expect("write root");
    let root = fs::canonicalize(&root).expect("canonical write root");
    let target = root.join("target.ptz");
    fs::write(&target, b"old bytes").expect("target exists");
    let roots = std::slice::from_ref(&root);

    let mut fields = serde_json::Map::new();
    fields.insert("operation".to_owned(), Value::from("delete_file"));
    fields.insert(
        "path".to_owned(),
        Value::from(target.to_string_lossy().to_string()),
    );
    let prepared = execute("prepare_destructive", &fields, true, &[], roots);
    let token = prepared["result"]["confirmation_token"]
        .as_str()
        .expect("token")
        .to_owned();

    let name = token_name(&token).expect("token name");
    let claim = PathBuf::from(format!("{TOKEN_PREFIX}{token}.used"));
    FAIL_CONSUME_FINALIZE.store(true, Ordering::SeqCst);
    let mut call = serde_json::Map::new();
    call.insert(
        "path".to_owned(),
        Value::from(target.to_string_lossy().to_string()),
    );
    call.insert("confirmation_token".to_owned(), Value::from(token));
    let failed = execute("delete_file", &call, true, &[], roots);
    assert_eq!(
        failed["error"]["code"], "internal",
        "finalize failure is reported"
    );

    let dir = Dir::open_ambient_dir(&root, ambient_authority()).expect("root handle");
    assert!(
        dir.symlink_metadata(Path::new(TOKEN_DIR).join(&claim))
            .is_ok(),
        "claim is kept when finalizing fails"
    );
    assert!(
        dir.symlink_metadata(Path::new(TOKEN_DIR).join(&name))
            .is_ok(),
        "token record is kept when finalizing fails"
    );
    assert!(target.exists(), "no mutation was authorized");
    let _ = fs::remove_dir_all(&base);
}

/// RED proof: `store_token` and `consume` resolved TOKEN_DIR with ambient
/// authority, so a symlink at that name redirected reads and writes
/// outside the write root. Green: the root handle refuses the symlink.
#[cfg(unix)]
#[test]
fn token_directory_symlink_cannot_redirect_consumption() {
    let _guard = STAGE_LOCK.lock().expect("stage lock");
    let base = std::env::temp_dir().join(format!("photrez-token-link-{}-", new_id()));
    let root = base.join("write");
    let outside = base.join("outside");
    fs::create_dir_all(&root).expect("write root");
    fs::create_dir_all(&outside).expect("outside dir");
    let root = fs::canonicalize(&root).expect("canonical write root");
    let target = root.join("target.ptz");
    fs::write(&target, b"old bytes").expect("target exists");
    let roots = std::slice::from_ref(&root);

    let mut fields = serde_json::Map::new();
    fields.insert("operation".to_owned(), Value::from("delete_file"));
    fields.insert(
        "path".to_owned(),
        Value::from(target.to_string_lossy().to_string()),
    );
    let prepared = execute("prepare_destructive", &fields, true, &[], roots);
    let token = prepared["result"]["confirmation_token"]
        .as_str()
        .expect("token")
        .to_owned();

    fs::remove_dir_all(root.join(TOKEN_DIR)).expect("remove the real token dir");
    let record_name = token_name(&token).expect("token name");
    fs::write(
        outside.join(&record_name),
        json!({
            "token": token,
            "operation": "delete_file",
            "path": target.to_string_lossy(),
            "expires_ms": now_ms() + 60_000,
        })
        .to_string(),
    )
    .expect("outside token record");
    std::os::unix::fs::symlink(&outside, root.join(TOKEN_DIR)).expect("token dir symlink");

    let mut call = serde_json::Map::new();
    call.insert(
        "path".to_owned(),
        Value::from(target.to_string_lossy().to_string()),
    );
    call.insert("confirmation_token".to_owned(), Value::from(token));
    let result = execute("delete_file", &call, true, &[], roots);
    assert_eq!(
        result["error"]["code"], "confirmation_replay",
        "symlink redirection is refused"
    );
    assert!(target.exists(), "target was not deleted");
    assert!(
        outside.join(&record_name).is_file(),
        "outside token record was not consumed"
    );
    let _ = fs::remove_dir_all(&base);
}

/// RED proof: `entries()` was process-local, so after the index lost the
/// id `recover` returned `unknown entry` although the staged file and its
/// metadata still existed. Green: the id is rebuilt from that metadata.
#[test]
fn recovery_id_survives_a_new_process() {
    let _guard = STAGE_LOCK.lock().expect("stage lock");
    let base = std::env::temp_dir().join(format!("photrez-recover-{}-", new_id()));
    let root = base.join("root");
    fs::create_dir_all(&root).expect("root exists");
    let root = fs::canonicalize(root).expect("root canonicalizes");
    let target = root.join("target.ptz");
    fs::write(&target, b"original bytes").expect("target exists");
    let roots = std::slice::from_ref(&root);

    let id = stage(&target, "delete_file", roots).expect("stage succeeds");
    // A new process starts with an empty in-memory index.
    entries().lock().expect("index").remove(&id);
    assert!(!target.exists(), "original is quarantined");

    let restored = recover(&id, roots).expect("recovery rebuilds from metadata");
    assert_eq!(restored, target);
    assert_eq!(fs::read(&target).expect("restored"), b"original bytes");
    assert!(
        !root
            .join(QUARANTINE_DIR)
            .join(format!("{id}.json"))
            .exists(),
        "metadata is removed after a successful restore"
    );
    let _ = fs::remove_dir_all(&base);
}

/// RED proof: an occupied destination refused recovery but the id was
/// lost with the in-memory index, so a retry after restart was impossible.
/// Green: refusal leaves metadata on disk and the id stays usable.
#[test]
fn occupied_destination_keeps_the_recovery_id_after_restart() {
    let _guard = STAGE_LOCK.lock().expect("stage lock");
    let base = std::env::temp_dir().join(format!("photrez-occupied-{}-", new_id()));
    let root = base.join("root");
    fs::create_dir_all(&root).expect("root exists");
    let root = fs::canonicalize(root).expect("root canonicalizes");
    let target = root.join("target.ptz");
    fs::write(&target, b"original bytes").expect("target exists");
    let roots = std::slice::from_ref(&root);

    let id = stage(&target, "delete_file", roots).expect("stage succeeds");
    entries().lock().expect("index").remove(&id);
    fs::write(&target, b"other writer").expect("destination occupied");
    let refused = recover(&id, roots).expect_err("occupied destination is refused");
    assert_eq!(refused["error"]["code"], "output_exists");
    assert!(
        root.join(QUARANTINE_DIR)
            .join(format!("{id}.json"))
            .is_file(),
        "refusal keeps the recovery metadata"
    );

    entries().lock().expect("index").remove(&id);
    fs::remove_file(&target).expect("destination freed");
    let restored = recover(&id, roots).expect("retry after restart succeeds");
    assert_eq!(fs::read(restored).expect("restored"), b"original bytes");
    let _ = fs::remove_dir_all(&base);
}

/// RED proof: a process-global hard-link flag leaked into other tests that
/// published through the same helper, and the assertion did not prove that
/// this restore took the fallback. Green: the injection is thread-local and
/// the fallback is observed for the intended recover call. An occupied
/// destination still keeps the staged file and recovery id.
#[test]
fn restore_falls_back_when_hard_links_are_unavailable() {
    let _guard = STAGE_LOCK.lock().expect("stage lock");
    FAIL_HARD_LINK.with(|flag| flag.set(false));
    HARD_LINK_FALLBACK_USED.with(|flag| flag.set(false));
    let base = std::env::temp_dir().join(format!("photrez-restore-fallback-{}", new_id()));
    fs::create_dir_all(&base).expect("test root is created");
    let base = fs::canonicalize(&base).expect("root canonicalizes");
    let target = base.join("target.ptz");
    fs::write(&target, b"original bytes").expect("original is written");
    let roots = std::slice::from_ref(&base);
    let id = stage(&target, "delete_file", roots).expect("stage succeeds");
    let staged = base.join(QUARANTINE_DIR).join(format!("{id}.bin"));
    let metadata = base.join(QUARANTINE_DIR).join(format!("{id}.json"));

    // An occupied destination is refused before publishing, so the staged
    // bytes and the recovery id stay available for a retry.
    fs::write(&target, b"other writer").expect("destination occupied");
    let refused = recover(&id, roots).expect_err("occupied destination is refused");
    assert_eq!(refused["error"]["code"], "output_exists");
    assert!(staged.is_file(), "staged file is retained");
    assert!(metadata.is_file(), "recovery record is retained");
    assert!(
        entries().lock().expect("index").contains_key(&id),
        "recovery id is retained"
    );

    fs::remove_file(&target).expect("destination freed");
    // Scope the failure to this thread's publish: a parallel test must not
    // consume it, and this recover must exercise the rename reservation.
    FAIL_HARD_LINK.with(|flag| flag.set(true));
    let restored = recover(&id, roots).expect("restore works without hard links");
    assert!(
        HARD_LINK_FALLBACK_USED.with(|flag| flag.get()),
        "the intended recover exercised the fallback"
    );
    assert_eq!(restored, target);
    assert_eq!(
        fs::read(&target).expect("original restored"),
        b"original bytes"
    );
    assert!(!staged.exists(), "staged file was consumed");
    assert!(!metadata.exists(), "recovery record was consumed");
    let _ = fs::remove_dir_all(&base);
}

/// RED: the rename fallback restored the name and then the record was
/// removed with no flush of the destination entry, so a crash could keep
/// the record removal and lose the rename. GREEN: the entry is flushed,
/// a lost flush keeps the record, and the caller learns the file is visible
/// even though the rename is not yet durable.
#[test]
fn restore_fallback_flush_failure_reports_the_visible_rename() {
    let _guard = STAGE_LOCK.lock().expect("stage lock");
    let _faults = Faults;
    HARD_LINK_FALLBACK_USED.with(|flag| flag.set(false));
    let base = std::env::temp_dir().join(format!("photrez-restore-flush-{}", new_id()));
    fs::create_dir_all(&base).expect("test root is created");
    let base = fs::canonicalize(&base).expect("root canonicalizes");
    let target = base.join("target.ptz");
    fs::write(&target, b"original bytes").expect("original is written");
    let roots = std::slice::from_ref(&base);
    let id = stage(&target, "delete_file", roots).expect("stage succeeds");
    let metadata = base.join(QUARANTINE_DIR).join(format!("{id}.json"));
    FAIL_HARD_LINK.with(|flag| flag.set(true));
    FAIL_RESTORE_SYNC.store(true, Ordering::SeqCst);

    let failed = recover(&id, roots).expect_err("a lost flush is reported");

    assert_eq!(failed["error"]["code"], "restored_not_durable");
    assert_eq!(failed["error"]["entry_id"], id.as_str());
    assert_eq!(
        fs::read(&target).expect("the rename is visible"),
        b"original bytes"
    );
    assert!(metadata.is_file(), "the record is kept for crash recovery");
    let _ = fs::remove_dir_all(&base);
}

/// Invalid metadata must never point a restore outside the write roots.
#[test]
fn recovery_rejects_metadata_pointing_outside_the_roots() {
    let base = std::env::temp_dir().join(format!("photrez-stale-{}-", new_id()));
    let root = base.join("root");
    fs::create_dir_all(&root).expect("root exists");
    let root = fs::canonicalize(root).expect("root canonicalizes");
    let quarantine = root.join(QUARANTINE_DIR);
    fs::create_dir_all(&quarantine).expect("quarantine exists");
    let id = "bad-entry";
    let outside = base.join("outside.ptz");
    fs::write(quarantine.join(format!("{id}.bin")), b"bytes").expect("staged file");
    fs::write(
        quarantine.join(format!("{id}.json")),
        json!({
            "entry_id": id,
            "original": outside.to_string_lossy(),
        })
        .to_string(),
    )
    .expect("metadata");

    let roots = std::slice::from_ref(&root);
    let error = recover(id, roots).expect_err("outside original is refused");
    assert_eq!(error["error"]["code"], "invalid_input");
    assert!(!outside.exists(), "outside path was not touched");
    let _ = fs::remove_dir_all(&base);
}

/// RED proof: `fs::rename(&staged, &original)` published whatever sat at
/// the staged path, including a directory substituted after staging.
/// Green: restore inspects the staged entry and refuses non-regular data.
#[test]
fn restore_refuses_a_non_regular_staged_entry() {
    let _guard = STAGE_LOCK.lock().expect("stage lock");
    let base = std::env::temp_dir().join(format!("photrez-staged-kind-{}-", new_id()));
    let root = base.join("root");
    fs::create_dir_all(&root).expect("root exists");
    let root = fs::canonicalize(root).expect("root canonicalizes");
    let target = root.join("target.ptz");
    fs::write(&target, b"original bytes").expect("target exists");
    let roots = std::slice::from_ref(&root);
    let id = stage(&target, "delete_file", roots).expect("stage succeeds");
    let staged = root.join(QUARANTINE_DIR).join(format!("{id}.bin"));
    fs::remove_file(&staged).expect("remove staged file");
    fs::create_dir(&staged).expect("publish a directory at the staged path");

    let refused = recover(&id, roots).expect_err("non-regular staged entry is refused");
    assert_eq!(refused["error"]["code"], "recovery_failed");
    assert!(!target.exists(), "nothing was restored");
    let _ = fs::remove_dir_all(&base);
}

/// RED proof: restore used the absolute path saved at staging time, so a
/// parent replaced with a symlink redirected the final rename outside the
/// approved root. Green: the retained root handle resolves only relative
/// paths inside the root and refuses the switched parent.
#[cfg(unix)]
#[test]
fn restore_stays_bound_to_the_staging_root() {
    let _guard = STAGE_LOCK.lock().expect("stage lock");
    let base = std::env::temp_dir().join(format!("photrez-bound-{}-", new_id()));
    fs::create_dir_all(&base).expect("base exists");
    // macOS exposes the temp directory through a symlink. Use its
    // canonical form for every path so root containment is unambiguous.
    let base = fs::canonicalize(&base).expect("base canonicalizes");
    let root = base.join("root");
    let parent = root.join("sub");
    fs::create_dir_all(&parent).expect("parent exists");
    let target = parent.join("target.ptz");
    fs::write(&target, b"original bytes").expect("target exists");
    let roots = std::slice::from_ref(&root);
    let id = stage(&target, "delete_file", roots).expect("stage succeeds");

    let outside = base.join("outside");
    fs::create_dir_all(&outside).expect("outside dir exists");
    fs::remove_dir_all(root.join("sub")).expect("remove the original parent");
    std::os::unix::fs::symlink(&outside, root.join("sub")).expect("switch the parent");

    let refused = recover(&id, roots).expect_err("switched parent is refused");
    assert_eq!(refused["error"]["code"], "recovery_failed");
    assert!(
        !outside.join("target.ptz").exists(),
        "nothing was written outside the root"
    );
    let _ = fs::remove_dir_all(&base);
}

/// RED proof: each `stage` opened a fresh `Dir`, so two entries from one
/// configured root kept different handles. Green: both entries share the
/// single trusted handle cached for that root, and both still restore.
#[test]
fn recovery_entries_share_one_root_handle() {
    let _guard = STAGE_LOCK.lock().expect("stage lock");
    let base = std::env::temp_dir().join(format!("photrez-handles-{}-", new_id()));
    fs::create_dir_all(&base).expect("test root");
    let base = fs::canonicalize(&base).expect("canonical root");
    let first = base.join("first.ptz");
    let second = base.join("second.ptz");
    fs::write(&first, b"first bytes").expect("first file");
    fs::write(&second, b"second bytes").expect("second file");
    let roots = std::slice::from_ref(&base);

    let first_id = stage(&first, "delete_file", roots).expect("first stage");
    let second_id = stage(&second, "delete_file", roots).expect("second stage");
    let (dir_handle, quarantine_handle) = {
        let index = entries().lock().expect("index");
        let first_entry = index.get(&first_id).expect("first entry");
        let second_entry = index.get(&second_id).expect("second entry");
        assert!(
            Arc::ptr_eq(&first_entry.dir, &second_entry.dir),
            "entries from one root share one handle"
        );
        assert!(
            Arc::ptr_eq(&first_entry.quarantine, &second_entry.quarantine),
            "entries from one root share one quarantine handle"
        );
        (first_entry.dir.clone(), first_entry.quarantine.clone())
    };
    // A cold load must reuse the cached quarantine handle instead of
    // opening a new descriptor for every entry.
    entries().lock().expect("index").clear();
    let loaded = load_entry(&first_id, roots).expect("cold load");
    assert!(
        Arc::ptr_eq(&loaded.dir, &dir_handle),
        "cold load reuses the root handle"
    );
    assert!(
        Arc::ptr_eq(&loaded.quarantine, &quarantine_handle),
        "cold load reuses the quarantine handle"
    );
    entries()
        .lock()
        .expect("index")
        .insert(first_id.clone(), loaded);
    assert!(recover(&first_id, roots).is_ok(), "first entry restores");
    assert!(recover(&second_id, roots).is_ok(), "second entry restores");
    let _ = fs::remove_dir_all(&base);
}

/// RED proof: a regular file at `.photrez-quarantine` made the probe fail
/// and was reported as `unsupported_volume` although the volume was fine.
/// Green: the probe failure is a pre-stage recovery failure that asks the
/// caller to clear the path and reuse the same unexpired token. The later
/// stage failure still requires a fresh token because it consumed one.
#[test]
fn occupied_quarantine_path_is_a_pre_stage_failure() {
    let _guard = STAGE_LOCK.lock().expect("stage lock");
    let base = std::env::temp_dir().join(format!("photrez-probe-{}-", new_id()));
    let root = base.join("root");
    fs::create_dir_all(&root).expect("root exists");
    let root = fs::canonicalize(root).expect("root canonicalizes");
    let target = root.join("target.ptz");
    let source = root.join("source.ptz");
    fs::write(&target, b"original bytes").expect("target exists");
    fs::write(&source, b"new bytes").expect("source exists");
    fs::write(root.join(QUARANTINE_DIR), b"blocking file").expect("quarantine path is a file");
    let roots = std::slice::from_ref(&root);

    let mut prepare = serde_json::Map::new();
    prepare.insert("operation".to_owned(), Value::from("overwrite_file"));
    prepare.insert(
        "path".to_owned(),
        Value::from(target.to_string_lossy().to_string()),
    );
    let prepared = execute("prepare_destructive", &prepare, true, roots, roots);
    let token = prepared["result"]["confirmation_token"]
        .as_str()
        .expect("token is issued beside quarantine")
        .to_owned();

    let mut call = serde_json::Map::new();
    call.insert(
        "source".to_owned(),
        Value::from(source.to_string_lossy().to_string()),
    );
    call.insert(
        "path".to_owned(),
        Value::from(target.to_string_lossy().to_string()),
    );
    call.insert("confirmation_token".to_owned(), Value::from(token));
    let result = execute("overwrite_file", &call, true, roots, roots);

    assert_eq!(result["error"]["code"], "recovery_failed");
    let action = result["error"]["next_action"]
        .as_str()
        .expect("next action");
    assert!(
        action.contains("Clear the blocking quarantine path"),
        "{action}"
    );
    assert!(
        action.contains("same unexpired confirmation token"),
        "{action}"
    );
    assert!(!action.contains("new confirmation token"), "{action}");
    assert!(!action.contains("restore_quarantine"), "{action}");
    assert_eq!(fs::read(&target).expect("target kept"), b"original bytes");
    assert_eq!(
        fs::read(root.join(QUARANTINE_DIR)).expect("blocker kept"),
        b"blocking file"
    );

    // The probe ran before `consume`, so the untouched token still works.
    fs::remove_file(root.join(QUARANTINE_DIR)).expect("blocker removed");
    let retried = execute("overwrite_file", &call, true, roots, roots);
    assert_eq!(retried["ok"], true, "the same token authorizes the retry");
    let entry_id = retried["result"]["entry_id"]
        .as_str()
        .expect("retry recovery id");
    fs::remove_file(&target).expect("destination freed for restore");
    recover(entry_id, roots).expect("retry can be restored");

    prepare.insert("operation".to_owned(), Value::from("delete_file"));
    let prepared = execute("prepare_destructive", &prepare, true, roots, roots);
    let token = prepared["result"]["confirmation_token"]
        .as_str()
        .expect("delete token is issued")
        .to_owned();
    let mut delete = serde_json::Map::new();
    delete.insert(
        "path".to_owned(),
        Value::from(target.to_string_lossy().to_string()),
    );
    delete.insert("confirmation_token".to_owned(), Value::from(token));
    // Unlike the earlier probe refusal, this stage failure follows consume.
    FAIL_STAGE_METADATA.store(true, Ordering::SeqCst);
    let failed = execute("delete_file", &delete, true, roots, roots);
    assert_eq!(failed["error"]["code"], "recovery_failed");
    assert!(
        failed["error"]["next_action"]
            .as_str()
            .expect("pre-stage action")
            .contains("new confirmation token"),
        "a consumed token is not offered for reuse"
    );
    assert!(
        !failed["error"]["next_action"]
            .as_str()
            .expect("pre-stage action")
            .contains("restore_quarantine"),
        "a failed stage has no recovery entry"
    );
    assert!(failed["error"].get("entry_id").is_none());
    assert_eq!(
        execute("delete_file", &delete, true, roots, roots)["error"]["code"],
        "confirmation_replay",
        "the failed stage consumed the token"
    );
    assert_eq!(fs::read(&target).expect("target kept"), b"original bytes");
    let _ = fs::remove_dir_all(&base);
}

/// RED proof: a publish conflict after the restore pre-check returned
/// `recovery_failed`, so the caller had no id to use after moving the file.
/// Green: a real publisher refuses the sentinel that appears after the
/// pre-check, and the id plus staged bytes survive for a retry.
#[test]
fn restore_conflict_after_the_check_keeps_the_recovery_entry() {
    let _guard = STAGE_LOCK.lock().expect("stage lock");
    let _faults = Faults;
    let base = std::env::temp_dir().join(format!("photrez-restore-conflict-{}-", new_id()));
    fs::create_dir_all(&base).expect("base exists");
    let root = fs::canonicalize(&base).expect("root canonicalizes");
    let target = root.join("target.ptz");
    fs::write(&target, b"original bytes").expect("target exists");
    let roots = std::slice::from_ref(&root);
    let id = stage(&target, "delete_file", roots).expect("stage succeeds");
    let staged = root.join(QUARANTINE_DIR).join(format!("{id}.bin"));

    FAIL_RESTORE_PUBLISH.store(true, Ordering::SeqCst);
    let conflict = recover(&id, roots).expect_err("late conflict is refused");
    assert_eq!(conflict["error"]["code"], "output_exists");
    assert_eq!(conflict["error"]["entry_id"], id.as_str());
    assert_eq!(
        fs::read(&staged).expect("staged bytes kept"),
        b"original bytes"
    );
    assert_eq!(
        fs::read(&target).expect("sentinel kept"),
        b"other writer",
        "the occupying file was not replaced"
    );

    fs::remove_file(&target).expect("free the destination before retry");
    let restored = recover(&id, roots).expect("retry restores the original");
    assert_eq!(restored, target);
    assert_eq!(
        fs::read(&target).expect("restored bytes"),
        b"original bytes"
    );
    let _ = fs::remove_dir_all(&base);
}

/// RED proof: the no-hard-link fallback reserved an empty file at the
/// original path before moving staged bytes. A stop between those steps
/// left the destination occupied, so a retry reported `output_exists` while
/// the real bytes stayed in quarantine. Green: the fallback moves in one
/// step, leaves no reservation, and a retry restores the full bytes.
#[test]
fn interrupted_restore_fallback_leaves_no_empty_destination() {
    let _guard = STAGE_LOCK.lock().expect("stage lock");
    let _faults = Faults;
    FAIL_HARD_LINK.with(|flag| flag.set(false));
    HARD_LINK_FALLBACK_USED.with(|flag| flag.set(false));
    let base = std::env::temp_dir().join(format!("photrez-restore-stop-{}-", new_id()));
    fs::create_dir_all(&base).expect("test root");
    let base = fs::canonicalize(&base).expect("root canonicalizes");
    let target = base.join("target.ptz");
    fs::write(&target, b"original bytes").expect("original file");
    let roots = std::slice::from_ref(&base);
    let id = stage(&target, "delete_file", roots).expect("stage succeeds");
    let staged = base.join(QUARANTINE_DIR).join(format!("{id}.bin"));

    FAIL_HARD_LINK.with(|flag| flag.set(true));
    FAIL_STAGE_BEFORE_MOVE.store(true, Ordering::SeqCst);
    let interrupted = recover(&id, roots).expect_err("interruption is reported");
    assert_eq!(interrupted["error"]["code"], "recovery_failed");
    assert!(
        !target.exists(),
        "no empty reservation at the original path"
    );
    assert_eq!(
        fs::read(&staged).expect("staged bytes kept"),
        b"original bytes"
    );
    assert!(
        base.join(QUARANTINE_DIR)
            .join(format!("{id}.json"))
            .is_file()
    );

    FAIL_HARD_LINK.with(|flag| flag.set(true));
    let restored = recover(&id, roots).expect("retry restores the original");
    assert!(HARD_LINK_FALLBACK_USED.with(|flag| flag.get()));
    assert_eq!(restored, target);
    assert_eq!(
        fs::read(&target).expect("restored bytes"),
        b"original bytes"
    );
    let _ = fs::remove_dir_all(&base);
}

/// A zero-byte original is still a regular file. The fallback must move it
/// without a size gate, so an empty source survives the quarantine round
/// trip instead of being rejected as an empty reservation.
#[test]
fn restore_fallback_preserves_an_empty_source() {
    let _guard = STAGE_LOCK.lock().expect("stage lock");
    FAIL_HARD_LINK.with(|flag| flag.set(false));
    HARD_LINK_FALLBACK_USED.with(|flag| flag.set(false));
    let base = std::env::temp_dir().join(format!("photrez-empty-restore-{}-", new_id()));
    fs::create_dir_all(&base).expect("test root");
    let base = fs::canonicalize(&base).expect("root canonicalizes");
    let target = base.join("empty.ptz");
    fs::write(&target, b"").expect("empty original");
    let roots = std::slice::from_ref(&base);
    let id = stage(&target, "delete_file", roots).expect("empty file stages");

    FAIL_HARD_LINK.with(|flag| flag.set(true));
    let restored = recover(&id, roots).expect("empty file restores");
    assert!(HARD_LINK_FALLBACK_USED.with(|flag| flag.get()));
    assert_eq!(restored, target);
    assert_eq!(fs::read(&target).expect("empty file kept"), b"");
    let _ = fs::remove_dir_all(&base);
}
