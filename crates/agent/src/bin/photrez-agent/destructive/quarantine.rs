use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use cap_std::fs::Dir;
#[cfg(unix)]
use cap_std::fs::MetadataExt;
use serde_json::{Value, json};

use super::QUARANTINE_DIR;
#[cfg(unix)]
use super::durability::sync_parent_entry;
use super::durability::{create_durable_parents, create_new_file, sync_dir_handle};
use super::error::{
    error, pre_stage_failed, published_unconfirmed, restored_not_durable, with_recovery_id,
};
#[cfg(test)]
use super::faults::*;
#[cfg(unix)]
use super::platform::open_dir_nofollow;
use super::platform::secure_private_dir;
use super::publish::{
    Publish, destination_names_staged, open_destination_parent, path_names_identity,
    publish_no_replace, restore_supported,
};
use super::roots::{
    inside, is_under_reserved_dir, lossless_path_text, root_dir_for, trusted_root_dir,
};
use super::token::read_regular_file;

// Bounds the fresh-id retry so a pathological collision cannot spin forever.
pub(super) const MAX_RECORD_ATTEMPTS: usize = 8;
#[derive(Clone)]
pub(super) struct Entry {
    pub(super) original: PathBuf,
    pub(super) root: PathBuf,
    pub(super) staged: PathBuf,
    pub(super) metadata: PathBuf,
    pub(super) dir: Arc<Dir>,
    pub(super) quarantine: Arc<Dir>,
}

pub(super) static ENTRIES: OnceLock<Mutex<HashMap<String, Entry>>> = OnceLock::new();

pub(super) fn entries() -> &'static Mutex<HashMap<String, Entry>> {
    ENTRIES.get_or_init(|| Mutex::new(HashMap::new()))
}
pub(super) static QUARANTINE_HANDLES: OnceLock<Mutex<HashMap<PathBuf, Arc<Dir>>>> = OnceLock::new();

pub(super) fn quarantine_handles() -> &'static Mutex<HashMap<PathBuf, Arc<Dir>>> {
    QUARANTINE_HANDLES.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Reuse one verified quarantine handle per canonical root. A recovery entry
/// keeps the handle it staged with, so a long-lived agent does not open one
/// descriptor per record. A cached handle is reused only while the reserved
/// name still resolves to it.
pub(super) fn quarantine_handle(dir: &Dir, root: &Path, create: bool) -> std::io::Result<Arc<Dir>> {
    let cached = quarantine_handles()
        .lock()
        .map_err(|_| std::io::Error::other("quarantine handle cache was poisoned"))?
        .get(root)
        .cloned();
    if let Some(handle) = cached {
        // Unix keeps a renamed directory reachable through its descriptor. A
        // stage through the cached handle would then land where a restart does
        // not look, so the name has to still resolve to that same directory.
        #[cfg(unix)]
        {
            let current = open_dir_nofollow(dir, QUARANTINE_DIR);
            if let Ok(current) = current
                && same_directory(&handle, &current)
            {
                return Ok(handle);
            }
        }
        // Windows directories open without delete sharing, so the name cannot
        // be replaced while the cached handle is held.
        #[cfg(not(unix))]
        return Ok(handle);
    }
    let secured = Arc::new(secure_private_dir(dir, root, QUARANTINE_DIR, create)?);
    quarantine_handles()
        .lock()
        .map_err(|_| std::io::Error::other("quarantine handle cache was poisoned"))?
        .insert(root.to_owned(), secured.clone());
    Ok(secured)
}

/// True when both handles name one directory. The reserved name alone cannot
/// prove this after a rename, because the descriptor survives it.
#[cfg(unix)]
pub(super) fn same_directory(left: &Dir, right: &Dir) -> bool {
    let metadata = |dir: &Dir| dir.open(Path::new(".")).and_then(|file| file.metadata());
    let (Ok(left), Ok(right)) = (metadata(left), metadata(right)) else {
        return false;
    };
    left.dev() == right.dev() && left.ino() == right.ino()
}
/// Move an original straight to its final quarantine name without reserving
/// an empty file there. The recovery id is exclusive to this call, so an
/// interruption leaves either the original in place or the full bytes staged;
/// a sidecar can never publish an empty placeholder as the original.
pub(super) fn stage_original(
    from_dir: &Dir,
    from: &Path,
    to_dir: &Dir,
    to: &Path,
) -> std::io::Result<()> {
    if !from_dir.symlink_metadata(from)?.file_type().is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "destructive operations require a regular file",
        ));
    }
    if to_dir.symlink_metadata(to).is_ok() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            "stage destination is occupied",
        ));
    }
    #[cfg(test)]
    if SUBSTITUTE_SOURCE_WITH_DIRECTORY.swap(false, Ordering::SeqCst) {
        let _ = from_dir.remove_file(from);
        from_dir
            .create_dir(from)
            .expect("test hook creates the substitute directory");
        from_dir
            .open_dir(from)
            .expect("test hook opens the substitute directory")
            .write(Path::new("child.ptz"), b"child bytes")
            .expect("test hook writes the child");
    }
    #[cfg(test)]
    if FAIL_STAGE_BEFORE_MOVE.swap(false, Ordering::SeqCst) {
        return Err(std::io::Error::other(
            "injected stage interruption before move",
        ));
    }
    // Re-check at move time: a directory substituted after the first check
    // must not be swept into quarantine by the rename.
    if !from_dir.symlink_metadata(from)?.file_type().is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "destructive operations require a regular file",
        ));
    }
    from_dir.rename(from, to_dir, to)
}

/// Write a recovery record under a fresh id. An exclusive-create collision
/// means another record owns that id; retry instead of deleting its sidecar.
/// An orphaned `.bin` also reserves the id: a new sidecar must never pair with
/// bytes staged by an earlier record. A write failure removes only the sidecar
/// created by this call.
#[cfg(test)]
pub(super) fn create_recovery_record(
    quarantine: &Dir,
    original: &str,
    operation: &str,
    mut next_id: impl FnMut() -> String,
) -> Result<(String, PathBuf, PathBuf), Value> {
    create_recovery_record_try(quarantine, original, operation, || Ok(next_id()))
}

pub(super) fn create_recovery_record_try(
    quarantine: &Dir,
    original: &str,
    operation: &str,
    mut next_id: impl FnMut() -> std::io::Result<String>,
) -> Result<(String, PathBuf, PathBuf), Value> {
    for _ in 0..MAX_RECORD_ATTEMPTS {
        let id = next_id()
            .map_err(|cause| pre_stage_failed(format!("cannot allocate recovery id: {cause}")))?;
        let staged = PathBuf::from(format!("{id}.bin"));
        let metadata = PathBuf::from(format!("{id}.json"));
        // Skip before creating the sidecar. An orphaned staged file belongs to
        // an older record and must not become this call's original bytes.
        if quarantine.symlink_metadata(&staged).is_ok() {
            continue;
        }
        let metadata_bytes = serde_json::to_vec(&json!({
            "entry_id": id,
            "original": original,
            "operation": operation,
        }))
        .unwrap_or_default();
        let mut file = match create_new_file(quarantine, &metadata) {
            Ok(file) => file,
            Err(cause) if cause.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(cause) => {
                return Err(pre_stage_failed(format!(
                    "cannot write recovery metadata: {cause}"
                )));
            }
        };
        #[cfg(test)]
        if FAIL_RECORD_WRITE.swap(false, Ordering::SeqCst) {
            drop(file);
            let _ = quarantine.remove_file(&metadata);
            return Err(pre_stage_failed(
                "injected record write failure: original left in place".to_owned(),
            ));
        }
        if let Err(cause) = file
            .write_all(&metadata_bytes)
            .and_then(|()| file.sync_all())
        {
            let _ = quarantine.remove_file(&metadata);
            return Err(pre_stage_failed(format!(
                "cannot write recovery metadata: {cause}"
            )));
        }
        return Ok((id, staged, metadata));
    }
    Err(pre_stage_failed(
        "cannot allocate a fresh recovery id".to_owned(),
    ))
}
/// A process-wide sequence keeps ids distinct when two stages read the same
/// clock nanosecond, including stages under different write roots whose
/// recovery indexes do not reject each other's ids.
pub(super) static NEXT_ID: AtomicU64 = AtomicU64::new(0);

/// Cryptographic OS randomness for id and confirmation token entropy; fails closed on error.
#[cfg(unix)]
pub(super) fn os_random_u128() -> std::io::Result<u128> {
    use std::io::Read as _;
    let mut buf = [0u8; 16];
    let mut file = std::fs::File::open("/dev/urandom")?;
    file.read_exact(&mut buf)?;
    Ok(u128::from_le_bytes(buf))
}

#[cfg(windows)]
#[allow(unsafe_code)]
pub(super) fn os_random_u128() -> std::io::Result<u128> {
    // SAFETY: BCryptGenRandom links bcrypt.dll and returns 32-bit NTSTATUS (>= 0 on success).
    const BCRYPT_USE_SYSTEM_PREFERRED_RNG: u32 = 0x0000_0002;
    #[link(name = "bcrypt")]
    unsafe extern "system" {
        fn BCryptGenRandom(
            algorithm: *mut std::ffi::c_void,
            buffer: *mut u8,
            length: u32,
            flags: u32,
        ) -> i32;
    }
    let mut buf = [0u8; 16];
    // SAFETY: `algorithm` is null as required by `BCRYPT_USE_SYSTEM_PREFERRED_RNG`,
    // and `BCryptGenRandom` writes exactly `buf.len()` bytes into `buf`.
    let status = unsafe {
        BCryptGenRandom(
            std::ptr::null_mut(),
            buf.as_mut_ptr(),
            buf.len() as u32,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    };
    if status >= 0 {
        Ok(u128::from_le_bytes(buf))
    } else {
        Err(std::io::Error::other(format!(
            "BCryptGenRandom failed with NTSTATUS 0x{:08x}",
            status as u32
        )))
    }
}

#[cfg(not(any(unix, windows)))]
pub(super) fn os_random_u128() -> std::io::Result<u128> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "OS cryptographic randomness is unavailable on this platform",
    ))
}

pub(super) fn try_new_id() -> std::io::Result<String> {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let sequence = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    let random = os_random_u128()?;
    Ok(format!(
        "{:x}-{:x}-{:x}-{:032x}",
        std::process::id(),
        nanos,
        sequence,
        random
    ))
}

#[cfg(test)]
pub(super) fn new_id() -> String {
    try_new_id().expect("OS cryptographic randomness is available in tests")
}

pub(super) fn now_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

/// Ids become file names under quarantine, so reject separators and parent
/// references from both tokens and recovery metadata read back from disk.
pub(super) fn valid_component(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 96
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}
/// Rebuild an entry from the metadata left under a configured write root.
/// Invalid or stale metadata is skipped, never trusted as a recovery target.
pub(super) fn load_entry(entry_id: &str, roots: &[PathBuf]) -> Result<Entry, Value> {
    if !valid_component(entry_id) {
        return Err(error("invalid_input", format!("unknown entry: {entry_id}")));
    }
    let canonical_roots: Vec<PathBuf> = roots
        .iter()
        .filter_map(|root| fs::canonicalize(root).ok())
        .collect();
    for root in &canonical_roots {
        let Ok(dir) = trusted_root_dir(root) else {
            continue;
        };
        // The record is only evidence when the directory that holds it is
        // private to the account running the agent. Otherwise another principal
        // could substitute a record and its staged bytes. Reuse the verified
        // handle for the read and for the later restore.
        let Ok(quarantine) = quarantine_handle(&dir, root, false) else {
            continue;
        };
        let metadata = PathBuf::from(format!("{entry_id}.json"));
        let staged = PathBuf::from(format!("{entry_id}.bin"));
        let Ok(text) = read_regular_file(&quarantine, &metadata) else {
            continue;
        };
        let Ok(value) = serde_json::from_str::<Value>(&text) else {
            continue;
        };
        if value.get("entry_id").and_then(Value::as_str) != Some(entry_id) {
            continue;
        }
        let Some(original_text) = value.get("original").and_then(Value::as_str) else {
            continue;
        };
        let original = PathBuf::from(original_text);
        if lossless_path_text(&original) != Some(original_text) {
            continue;
        }
        if original.as_os_str().is_empty()
            || original
                .components()
                .any(|part| matches!(part, std::path::Component::ParentDir))
            || !inside(&original, &canonical_roots)
            || canonical_roots
                .iter()
                .any(|candidate| is_under_reserved_dir(candidate, &original))
        {
            continue;
        }
        // The staged bytes are the original file, so their owner can differ from
        // the agent. The record in `.json` is what proves the pair came from
        // this agent; only a regular `.bin` is required here.
        match quarantine.symlink_metadata(&staged) {
            Ok(kind) if kind.file_type().is_file() => {}
            _ => continue,
        }
        return Ok(Entry {
            original,
            root: root.clone(),
            staged,
            metadata,
            dir,
            quarantine,
        });
    }
    Err(error("invalid_input", format!("unknown entry: {entry_id}")))
}

pub(super) fn stage(path: &Path, operation: &str, roots: &[PathBuf]) -> Result<String, Value> {
    stage_with_try_id(path, operation, roots, try_new_id)
}

#[cfg(test)]
pub(super) fn stage_with_id(
    path: &Path,
    operation: &str,
    roots: &[PathBuf],
    mut next_id: impl FnMut() -> String,
) -> Result<String, Value> {
    stage_with_try_id(path, operation, roots, || Ok(next_id()))
}

fn stage_with_try_id(
    path: &Path,
    operation: &str,
    roots: &[PathBuf],
    next_id: impl FnMut() -> std::io::Result<String>,
) -> Result<String, Value> {
    let (dir, root, relative) = root_dir_for(path, roots)?;
    let Some(original) = lossless_path_text(path) else {
        return Err(error(
            "invalid_input",
            "path does not have a lossless text form".to_owned(),
        ));
    };
    // Note: a whole directory must never be swept into quarantine by a
    // file-only operation; reject non-regular entries at the handle boundary.
    let entry_type = dir.symlink_metadata(&relative).map_err(|cause| {
        error(
            "invalid_input",
            format!("cannot inspect path before staging: {cause}"),
        )
    })?;
    if !entry_type.file_type().is_file() {
        return Err(error(
            "invalid_input",
            "destructive operations require a regular file".to_owned(),
        ));
    }
    let quarantine_dir = match quarantine_handle(&dir, &root, true) {
        Ok(dir) => dir,
        Err(cause) => {
            return Err(pre_stage_failed(format!(
                "cannot secure the staging directory: {cause}"
            )));
        }
    };
    // The quarantine directory is a new entry under the root. Persist it before
    // a record can name it, so a crash cannot leave an unreachable sidecar.
    #[cfg(unix)]
    if let Err(cause) = sync_dir_handle(&dir) {
        return Err(pre_stage_failed(format!(
            "cannot sync the write root: {cause}"
        )));
    }
    // Reject a file whose bytes could not be linked back after staging. Only
    // the actual file proves this: a per-file hard-link policy is invisible to
    // a probe file that the agent owns. The probe uses the original parent,
    // which is the directory restore links into.
    if let Err(cause) = restore_supported(&dir, &relative) {
        return Err(pre_stage_failed(format!(
            "cannot restore the file after staging: {cause}"
        )));
    }
    // Persist the record before moving the original. A failure here leaves the
    // original at its path, so no rollback is needed and no copy is orphaned.
    let (id, staged, metadata) =
        create_recovery_record_try(&quarantine_dir, original, operation, next_id)?;
    // Sync the quarantine directory through its retained capability handle.
    #[cfg(unix)]
    if let Err(cause) = sync_dir_handle(&quarantine_dir) {
        let _ = quarantine_dir.remove_file(&metadata);
        return Err(pre_stage_failed(format!(
            "cannot sync the quarantine directory: {cause}"
        )));
    }
    #[cfg(test)]
    if FAIL_STAGE_METADATA.swap(false, Ordering::SeqCst) {
        let _ = quarantine_dir.remove_file(&metadata);
        return Err(pre_stage_failed(
            "injected metadata failure: original left in place".to_owned(),
        ));
    }
    let entry = Entry {
        original: path.to_owned(),
        root,
        staged: staged.clone(),
        metadata: metadata.clone(),
        dir,
        quarantine: quarantine_dir,
    };
    // `stage_original` never leaves an empty file at the staged name, so a
    // sidecar cannot outlive an interrupted move and publish an empty original.
    // Only the sidecar created here may be removed; a pre-existing `.bin`
    // belongs elsewhere and is refused by the destination check.
    stage_original(&entry.dir, &relative, &entry.quarantine, &staged).map_err(|cause| {
        let _ = entry.quarantine.remove_file(&metadata);
        pre_stage_failed(format!("cannot stage file for recovery: {cause}"))
    })?;
    // Clone the retained handles before moving `entry` into the recovery index.
    let entry_dir = entry.dir.try_clone();
    let entry_quarantine = entry.quarantine.try_clone();
    // Register the entry before the durability step, so an id reported after a
    // sync failure still resolves through restore_quarantine.
    entries()
        .lock()
        .map_err(|_| error("internal", "recovery index lock was poisoned".to_owned()))?
        .insert(id.clone(), entry);
    let sync_result = sync_stage_handles(entry_dir, entry_quarantine, &relative);
    if let Err(cause) = sync_result {
        let mut response = error(
            "recovery_failed",
            format!("the file moved into quarantine but its metadata is not durable: {cause}"),
        );
        if let Some(object) = response.get_mut("error").and_then(Value::as_object_mut) {
            object.insert(
                "next_action".to_owned(),
                Value::from(format!(
                    "The bytes are staged. Call restore_quarantine with entry_id {id} after resolving the storage error."
                )),
            );
        }
        return Err(with_recovery_id(response, &id));
    }
    Ok(id)
}
fn sync_stage_handles(
    entry_dir: std::io::Result<Dir>,
    entry_quarantine: std::io::Result<Dir>,
    relative: &Path,
) -> std::io::Result<()> {
    #[cfg(test)]
    if FAIL_STAGE_SYNC.swap(false, Ordering::SeqCst) {
        return Err(std::io::Error::other("injected stage sync failure"));
    }
    #[cfg(unix)]
    {
        sync_parent_entry(&entry_dir?, relative)?;
        sync_dir_handle(&entry_quarantine?)?;
    }
    #[cfg(not(unix))]
    let _ = (entry_dir, entry_quarantine, relative);
    Ok(())
}

pub(super) fn recover(entry_id: &str, roots: &[PathBuf]) -> Result<PathBuf, Value> {
    // Leave the entry in the index until the restore succeeds, so every
    // failure stays retryable. An entry missing from the in-memory index is
    // rebuilt from metadata under a configured write root after a restart.
    let entry = {
        let cached = entries()
            .lock()
            .map_err(|_| error("internal", "recovery index lock was poisoned".to_owned()))?
            .get(entry_id)
            .cloned();
        match cached {
            Some(entry) => entry,
            None => {
                let loaded = load_entry(entry_id, roots)?;
                let mut index = entries().lock().map_err(|_| {
                    error("internal", "recovery index lock was poisoned".to_owned())
                })?;
                index.insert(entry_id.to_owned(), loaded.clone());
                loaded
            }
        }
    };
    let dir = &entry.dir;
    let original = &entry.original;
    let relative = original.strip_prefix(&entry.root).map_err(|_| {
        error(
            "invalid_input",
            "recovery target is outside its write root".to_owned(),
        )
    })?;
    let staged_kind = entry
        .quarantine
        .symlink_metadata(&entry.staged)
        .map_err(|cause| {
            error(
                "recovery_failed",
                format!("cannot inspect staged file: {cause}"),
            )
        })?;
    if !staged_kind.file_type().is_file() {
        return Err(error(
            "recovery_failed",
            "staged recovery entry is not a regular file".to_owned(),
        ));
    }
    // A previous attempt may have linked the original and then lost the
    // directory sync, reporting restored_not_durable with this record kept.
    // When the name still refers to the staged file, a retry must finish
    // that restore (sync, then cleanup) instead of refusing the name as
    // occupied by another writer. Any other occupant stays refused.
    #[cfg(unix)]
    let staged_identity = {
        use cap_std::fs::MetadataExt as _;
        Some((staged_kind.dev(), staged_kind.ino()))
    };
    #[cfg(not(unix))]
    let staged_identity: Option<(u64, u64)> = None;
    let mut already_linked = false;
    if dir.symlink_metadata(relative).is_ok() {
        // One parent handle serves both the identity check and the flush,
        // so a parent renamed in between cannot split them across two
        // different directories.
        let linked_parent =
            open_destination_parent(dir, relative)
                .ok()
                .filter(|(parent_dir, file_name)| {
                    destination_names_staged(
                        parent_dir,
                        file_name,
                        &entry.quarantine,
                        &entry.staged,
                    )
                });
        match linked_parent {
            Some((parent_dir, _file_name)) => match sync_dir_handle(&parent_dir) {
                Ok(()) => already_linked = true,
                Err(cause) => {
                    // The parent may have moved since the handle check:
                    // confirm the pathname still names the staged file
                    // before reporting the old path as holding it.
                    if !path_names_identity(original, staged_identity) {
                        return Err(published_unconfirmed(entry_id, original));
                    }
                    return Err(restored_not_durable(&cause, entry_id, original));
                }
            },
            None => {
                return Err(with_recovery_id(
                    error(
                        "output_exists",
                        "the original path is occupied; refusing to overwrite it".to_owned(),
                    ),
                    entry_id,
                ));
            }
        }
    }
    create_durable_parents(dir, &entry.root, relative).map_err(|cause| {
        error(
            "recovery_failed",
            format!("cannot recreate parent directory: {cause}"),
        )
    })?;
    // A file published after the pre-check is an occupancy conflict, not a
    // broken recovery record. Keep the entry and staged bytes so the caller
    // can move the file and retry with the same entry_id. A publication that
    // linked or moved the bytes but could not flush the entry is reported as
    // visible-but-not-durable, not as a failed restore; the record stays for
    // crash safety.
    // Publication, path confirmation, and recovery cleanup stay separate:
    // the staged name is kept until the original path is confirmed to
    // name the published file, and only then is recovery state dropped.
    let publication = if already_linked {
        Ok(Publish::Durable)
    } else {
        publish_no_replace(&entry.quarantine, &entry.staged, dir, relative, true)
    };
    match publication {
        Ok(Publish::Durable) => {
            if !path_names_identity(original, staged_identity) {
                return Err(published_unconfirmed(entry_id, original));
            }
        }
        Ok(Publish::NotDurable(cause)) => {
            if !path_names_identity(original, staged_identity) {
                return Err(published_unconfirmed(entry_id, original));
            }
            return Err(restored_not_durable(&cause, entry_id, original));
        }
        Err(cause) => {
            let value = if cause.kind() == std::io::ErrorKind::AlreadyExists {
                error(
                    "output_exists",
                    "the original path became occupied during restore".to_owned(),
                )
            } else {
                error("recovery_failed", format!("cannot restore file: {cause}"))
            };
            return Err(with_recovery_id(value, entry_id));
        }
    }
    // Confirmed: drop the kept staged name. A failed cleanup leaves a
    // second hard link; keep the record so that link stays discoverable.
    // The restored original now occupies `relative`, so a retry is
    // refused instead of republished.
    #[cfg(test)]
    let cleanup_failed = FAIL_PUBLISH_CLEANUP.swap(false, Ordering::SeqCst);
    #[cfg(not(test))]
    let cleanup_failed = false;
    let removed = !cleanup_failed && entry.quarantine.remove_file(&entry.staged).is_ok();
    if !removed && entry.quarantine.symlink_metadata(&entry.staged).is_ok() {
        return Ok(original.clone());
    }
    let _ = entry.quarantine.remove_file(&entry.metadata);
    entries()
        .lock()
        .map_err(|_| error("internal", "recovery index lock was poisoned".to_owned()))?
        .remove(entry_id);
    Ok(original.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn try_new_id_carries_128_bit_os_entropy_and_passes_validation() {
        let first = try_new_id().expect("OS randomness generates id");
        let second = try_new_id().expect("OS randomness generates second id");
        assert_ne!(first, second);
        let parts: Vec<&str> = first.split('-').collect();
        assert_eq!(
            parts.len(),
            4,
            "id must have 4 dash-separated parts: {first}"
        );
        assert_eq!(
            parts[3].len(),
            32,
            "random suffix must carry 128 bits of hex entropy: {first}"
        );
        assert!(
            valid_component(&first),
            "id must pass component validation: {first}"
        );
    }

    #[test]
    fn create_recovery_record_try_fails_closed_on_rng_error() {
        let base = std::env::temp_dir().join(format!(
            "photrez-rng-fail-{}",
            try_new_id().expect("temp dir id")
        ));
        fs::create_dir_all(&base).expect("temp dir created");
        let dir = Dir::open_ambient_dir(&base, cap_std::ambient_authority()).expect("dir opens");
        let result = create_recovery_record_try(&dir, "original.ptz", "delete_file", || {
            Err(std::io::Error::other("injected RNG failure"))
        });
        let _ = fs::remove_dir_all(&base);
        assert!(result.is_err(), "RNG failure must fail closed");
    }

    #[test]
    fn load_entry_rejects_recovery_targets_inside_token_dir() {
        use crate::destructive::TOKEN_DIR;
        let base = std::env::temp_dir().join(format!(
            "photrez-restore-token-dir-{}",
            try_new_id().expect("temp dir id")
        ));
        fs::create_dir_all(&base).expect("temp dir created");
        let root = fs::canonicalize(&base).expect("root canonicalizes");
        let dir = trusted_root_dir(&root).expect("trusted root opens");
        let quarantine = quarantine_handle(&dir, &root, true).expect("quarantine secures");
        let roots = vec![root.clone()];

        for (entry_id, sub) in [("tok-lower", TOKEN_DIR), ("tok-upper", ".PHOTREZ-TOKENS")] {
            let target = root.join(sub).join("token-replayed.json");
            let meta = json!({
                "entry_id": entry_id,
                "original": target.to_string_lossy(),
                "operation": "delete_file",
            });
            quarantine
                .write(format!("{entry_id}.json"), meta.to_string().as_bytes())
                .expect("sidecar written");
            quarantine
                .write(format!("{entry_id}.bin"), b"{\"token\":\"replayed\"}")
                .expect("staged bytes written");
            if cfg!(any(windows, target_os = "macos")) || sub == TOKEN_DIR {
                assert!(
                    load_entry(entry_id, &roots).is_err(),
                    "load_entry must refuse restoring into {sub}"
                );
            }
        }
        let _ = fs::remove_dir_all(&base);
    }
}
