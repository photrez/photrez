use std::io::{Read, Write};
use std::path::{Path, PathBuf};
#[cfg(test)]
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use cap_std::fs::{Dir, OpenOptions};
use serde_json::{Value, json};

use super::TOKEN_DIR;
use super::durability::create_new_file;
#[cfg(unix)]
use super::durability::sync_dir_handle;
use super::error::error;
#[cfg(test)]
use super::faults::*;
#[cfg(windows)]
use super::platform::replacement_dacl;
use super::platform::secure_private_dir;
use super::quarantine::{now_ms, valid_component};
use super::roots::{lossless_path_text, root_dir_for, trusted_root_dir, write_root_for};
pub(super) const TOKEN_TTL: Duration = Duration::from_secs(120);
pub(super) fn ttl() -> Duration {
    #[cfg(debug_assertions)]
    if let Ok(text) = std::env::var("PHOTREZ_DESTRUCTIVE_TTL_MS")
        && let Ok(ms) = text.parse::<u64>()
    {
        return Duration::from_millis(ms);
    }
    TOKEN_TTL
}
pub(super) const TOKEN_PREFIX: &str = "token-";

/// Bare file name of a token record inside the token directory. Keeping it
/// relative makes every later operation a Dir-relative call on the root handle.
pub(super) fn token_name(token: &str) -> Option<String> {
    if !valid_component(token) {
        return None;
    }
    Some(format!("{TOKEN_PREFIX}{token}.json"))
}
pub(super) fn replay() -> Value {
    error(
        "confirmation_replay",
        "the confirmation token is unknown or already used".to_owned(),
    )
}

/// Open the token directory from an authorized root handle. A symlink or a
/// non-directory at TOKEN_DIR is refused instead of followed, and the write
/// root is verified before the directory is created.
pub(super) fn token_dir_handle(root: &Path, create: bool) -> Result<Dir, Value> {
    let dir = trusted_root_dir(root)?;
    secure_private_dir(&dir, root, TOKEN_DIR, create).map_err(|cause| {
        error(
            "internal",
            format!("cannot secure token directory: {cause}"),
        )
    })
}

/// Open a record without following a symlink in the final component. The
/// returned handle is the entry that is checked and read, so a rename between
/// the check and the read cannot substitute another file.
#[cfg(unix)]
pub(super) fn open_entry_nofollow(dir: &Dir, name: &Path) -> std::io::Result<cap_std::fs::File> {
    use cap_std::fs::OpenOptionsExt;
    let mut options = OpenOptions::new();
    options
        .read(true)
        .custom_flags(crate::unix_policy::NO_FOLLOW | crate::unix_policy::NONBLOCK);
    dir.open_with(name, &options)
}

#[cfg(windows)]
pub(super) fn open_entry_nofollow(dir: &Dir, name: &Path) -> std::io::Result<cap_std::fs::File> {
    use cap_std::fs::OpenOptionsExt;
    const FILE_SHARE_READ: u32 = 0x1;
    const FILE_SHARE_WRITE: u32 = 0x2;
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    let mut options = OpenOptions::new();
    options
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    dir.open_with(name, &options)
}

#[cfg(not(any(unix, windows)))]
pub(super) fn open_entry_nofollow(_dir: &Dir, _name: &Path) -> std::io::Result<cap_std::fs::File> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "cannot open a record without following symlinks on this platform",
    ))
}

/// True when an opened entry belongs to the account running the agent.
#[cfg(unix)]
pub(super) fn entry_owner_matches(dir: &Dir, entry: &std::fs::File) -> std::io::Result<bool> {
    use std::os::unix::fs::MetadataExt;
    let _ = dir;
    Ok(entry.metadata()?.uid() == crate::unix_policy::effective_uid())
}

#[cfg(windows)]
pub(super) fn entry_owner_matches(dir: &Dir, entry: &std::fs::File) -> std::io::Result<bool> {
    let dir_handle = dir.try_clone()?.into_std_file();
    replacement_dacl::same_owner(entry, &dir_handle)
}

#[cfg(not(any(unix, windows)))]
pub(super) fn entry_owner_matches(_dir: &Dir, _entry: &std::fs::File) -> std::io::Result<bool> {
    Ok(false)
}

/// Largest supported token/recovery record. Legitimate records are a few
/// hundred bytes; the bound is on the read itself so a file that grows
/// after its metadata check still cannot exhaust memory.
pub(super) const MAX_RECORD_BYTES: u64 = 64 * 1024;

/// Read a record through the directory handle, rejecting symlinks, non-regular
/// entries, and entries another principal left behind.
pub(super) fn read_regular_file(dir: &Dir, name: &Path) -> Result<String, std::io::Error> {
    let entry = open_entry_nofollow(dir, name)?.into_std();
    let metadata = entry.metadata()?;
    if !metadata.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "record is not a regular file",
        ));
    }
    if !entry_owner_matches(dir, &entry)? {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "record is owned by another principal",
        ));
    }
    let mut bytes = Vec::new();
    entry.take(MAX_RECORD_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_RECORD_BYTES {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "record exceeds the maximum supported size",
        ));
    }
    String::from_utf8(bytes)
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidData, "record is not UTF-8"))
}

pub(super) fn cleanup_expired_tokens(dir: &Dir) {
    let now = now_ms();
    let Ok(items) = dir.entries() else {
        return;
    };
    for item in items.flatten() {
        let name = item.file_name();
        let name = name.to_string_lossy();
        if !name.starts_with(TOKEN_PREFIX) {
            continue;
        }
        if name.ends_with(".used") {
            let json = name
                .strip_suffix(".used")
                .map(|stem| format!("{stem}.json"))
                .unwrap_or_default();
            if dir.symlink_metadata(&json).is_err() {
                let _ = item.remove_file();
                continue;
            }
        }
        if !name.ends_with(".json") {
            continue;
        }
        let expired = read_regular_file(dir, Path::new(&*name))
            .ok()
            .and_then(|text| serde_json::from_str::<Value>(&text).ok())
            .and_then(|value| value.get("expires_ms").and_then(Value::as_u64))
            .is_some_and(|expires| (expires as u128) <= now);
        if expired {
            let _ = item.remove_file();
        }
    }
}

/// Test-only injection for a token write that fails after exclusive creation.
#[cfg(test)]
pub(super) static FAIL_TOKEN_WRITE: AtomicBool = AtomicBool::new(false);

#[cfg(test)]
pub(super) fn write_token_record(
    handle: &mut cap_std::fs::File,
    bytes: &[u8],
) -> std::io::Result<()> {
    if FAIL_TOKEN_WRITE.swap(false, Ordering::SeqCst) {
        return Err(std::io::Error::other("injected token write failure"));
    }
    handle.write_all(bytes)
}

#[cfg(not(test))]
pub(super) fn write_token_record(
    handle: &mut cap_std::fs::File,
    bytes: &[u8],
) -> std::io::Result<()> {
    handle.write_all(bytes)
}

pub(super) fn store_token(
    root: &Path,
    token: &str,
    operation: &str,
    path: &Path,
) -> Result<(), Value> {
    let Some(name) = token_name(token) else {
        return Err(error("internal", "invalid confirmation token".to_owned()));
    };
    let Some(path_text) = lossless_path_text(path) else {
        return Err(error(
            "invalid_input",
            "path does not have a lossless text form".to_owned(),
        ));
    };
    let dir = token_dir_handle(root, true)?;
    cleanup_expired_tokens(&dir);
    let bytes = serde_json::to_vec(&json!({
        "token": token,
        "operation": operation,
        "path": path_text,
        "expires_ms": now_ms() + ttl().as_millis(),
    }))
    .unwrap_or_default();
    let record = Path::new(&name);
    let mut handle = create_new_file(&dir, record).map_err(|cause| {
        error(
            "internal",
            format!("cannot store confirmation token: {cause}"),
        )
    })?;
    if let Err(cause) = write_token_record(&mut handle, &bytes) {
        drop(handle);
        let _ = dir.remove_file(record);
        return Err(error(
            "internal",
            format!("cannot store confirmation token: {cause}"),
        ));
    }
    Ok(())
}

/// The claim file is the cross-process single-use gate: `create_new` lets only
/// one caller through even when two CLI processes race on the same token.
pub(super) fn consume(
    token: &str,
    operation: &str,
    path: &Path,
    write_roots: &[PathBuf],
) -> Result<(), Value> {
    let root = write_root_for(path, write_roots)?;
    root_dir_for(path, write_roots)?;
    let Some(name) = token_name(token) else {
        return Err(replay());
    };
    let dir = match token_dir_handle(&root, false) {
        Ok(dir) => dir,
        Err(_) => return Err(replay()),
    };
    let record = Path::new(&name);
    let claim = PathBuf::from(format!("{TOKEN_PREFIX}{token}.used"));
    create_new_file(&dir, &claim).map_err(|_| replay())?;
    let text = match read_regular_file(&dir, record) {
        Ok(text) => text,
        Err(_) => {
            let _ = dir.remove_file(&claim);
            return Err(replay());
        }
    };
    let value = match serde_json::from_str::<Value>(&text) {
        Ok(value) => value,
        Err(_) => {
            let _ = dir.remove_file(&claim);
            return Err(replay());
        }
    };
    let Some(path_text) = lossless_path_text(path) else {
        let _ = dir.remove_file(&claim);
        return Err(replay());
    };
    let matches = value.get("token").and_then(Value::as_str) == Some(token)
        && value.get("operation").and_then(Value::as_str) == Some(operation)
        && value.get("path").and_then(Value::as_str) == Some(path_text);
    if !matches {
        let _ = dir.remove_file(&claim);
        return Err(error(
            "confirmation_mismatch",
            "the confirmation token does not match this operation and path".to_owned(),
        ));
    }
    let expired = value
        .get("expires_ms")
        .and_then(Value::as_u64)
        .is_none_or(|expires| (expires as u128) <= now_ms());
    #[cfg(test)]
    let finalized = if FAIL_CONSUME_FINALIZE.swap(false, Ordering::SeqCst) {
        Err(std::io::Error::other("injected finalize failure"))
    } else {
        dir.remove_file(record)
    };
    #[cfg(not(test))]
    let finalized = dir.remove_file(record);
    if let Err(cause) = finalized {
        // Keep the claim: once the record is gone it is the only single-use
        // evidence. Releasing it here would let a retry claim the token again.
        return Err(error(
            "internal",
            format!("cannot finalize confirmation token: {cause}"),
        ));
    }
    let _ = dir.remove_file(&claim);
    // Persist the consumption before authorizing staging: without the
    // flush a crash could lose both removals and revive a spent token
    // whose record was already durable. Flush the very handle the
    // removals went through, not a pathname reopening of it.
    #[cfg(unix)]
    if let Err(cause) = sync_dir_handle(&dir) {
        return Err(error(
            "internal",
            format!("cannot persist confirmation consumption: {cause}"),
        ));
    }
    if expired {
        return Err(error(
            "confirmation_expired",
            "the confirmation token has expired".to_owned(),
        ));
    }
    Ok(())
}
