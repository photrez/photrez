//! Opt-in destructive file operations for the headless agent.
//!
//! Destructive work is disabled unless the process started with
//! `--allow-destructive`. Each action needs a single-use token issued by
//! `prepare_destructive` and bound to one operation and one canonical path.
//! Tokens and recovery metadata live under the write root so both survive a
//! process restart. Token files are reached only through a handle on that
//! root, so a symlink cannot redirect them outside it. Before any mutation, a
//! recovery record naming the original path is written under the write root;
//! then the file moves into quarantine. If writing the record fails, the
//! original stays untouched. Only this opt-in path can replace a destination:
//! with `--allow-destructive` and a valid token `overwrite_file` quarantines
//! the original before publishing replacement bytes at the same path.
//! A crash after writing the recovery record but before returning a result can
//! leave a record whose id the caller did not receive.
//! A restore that races an in-flight overwrite can publish first; the
//! overwrite then fails closed and its rollback cannot tell recovery ran. A
//! restore whose staged link survives cleanup keeps its entry, so a retry
//! reports the restored path as occupied.

#[cfg(test)]
use std::cell::Cell;
use std::collections::HashMap;
use std::fs;
use std::io::Read;
use std::io::Write;
use std::path::{Path, PathBuf};
#[cfg(test)]
use std::sync::atomic::AtomicBool;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use cap_std::ambient_authority;
use cap_std::fs::{Dir, OpenOptions};
#[cfg(unix)]
use cap_std::fs::{MetadataExt, OpenOptionsExt};
use serde_json::{Value, json};

const TOKEN_TTL: Duration = Duration::from_secs(120);
const QUARANTINE_DIR: &str = ".photrez-quarantine";
// Tokens live beside quarantine, not inside it: a staging failure may leave a
// file named `.photrez-quarantine`, which must not block confirmation issuance.
const TOKEN_DIR: &str = ".photrez-tokens";
// Bounds the fresh-id retry so a pathological collision cannot spin forever.
const MAX_RECORD_ATTEMPTS: usize = 8;

/// Test-only injection for a recovery-record write failure. The original has
/// not moved yet at that point. Mirrors the `fail_finalize_sync` pattern in
/// the save stream.
#[cfg(test)]
static FAIL_STAGE_METADATA: AtomicBool = AtomicBool::new(false);

/// Test-only injection for a write failure after the recovery sidecar has been
/// created. Cleanup must remove only that sidecar, never a colliding record.
#[cfg(test)]
static FAIL_RECORD_WRITE: AtomicBool = AtomicBool::new(false);

/// Test-only injection for a token-record removal that fails after the claim
/// is held. Mirrors the `FAIL_STAGE_METADATA` pattern.
#[cfg(test)]
static FAIL_CONSUME_FINALIZE: AtomicBool = AtomicBool::new(false);

// Test-only injection for a hard-link failure. Thread-local so a parallel
// publish on another test thread cannot consume the injected failure.
#[cfg(test)]
thread_local! {
    // Initializers are already const; clippy flags the macro declaration.
    #[allow(clippy::missing_const_for_thread_local)]
    static FAIL_HARD_LINK: Cell<bool> = const { Cell::new(false) };
    #[allow(clippy::missing_const_for_thread_local)]
    static FAIL_HARD_LINK_TRANSIENT: Cell<bool> = const { Cell::new(false) };
    #[allow(clippy::missing_const_for_thread_local)]
    static FAIL_HARD_LINK_PERMISSION: Cell<bool> = const { Cell::new(false) };
    #[allow(clippy::missing_const_for_thread_local)]
    static HARD_LINK_FALLBACK_USED: Cell<bool> = const { Cell::new(false) };
}

/// Test-only injection for a source copy failure after a partial write.
#[cfg(test)]
static FAIL_SOURCE_COPY: AtomicBool = AtomicBool::new(false);

/// Test-only injection for a stop between sidecar creation and the original
/// moving into quarantine. No staged file may exist at that point.
#[cfg(test)]
static FAIL_STAGE_BEFORE_MOVE: AtomicBool = AtomicBool::new(false);

/// Test-only injection that substitutes a directory for the source file after
/// `stage_original`'s regular-file check, before the move. The move-time
/// re-check must refuse it and leave the directory in place.
#[cfg(test)]
static SUBSTITUTE_SOURCE_WITH_DIRECTORY: AtomicBool = AtomicBool::new(false);

/// Test-only injection for a directory sync failure after the original has
/// moved into quarantine. The response must still name the recovery id.
#[cfg(test)]
static FAIL_STAGE_SYNC: AtomicBool = AtomicBool::new(false);

/// Test-only injection for a temp cleanup failure after publication. The
/// destination is already live and must not be reported as a write failure.
#[cfg(test)]
static FAIL_PUBLISH_CLEANUP: AtomicBool = AtomicBool::new(false);

/// Test-only injection for a destination-directory sync failure after the new
/// name exists but before the source link is removed.
#[cfg(test)]
static FAIL_PUBLISH_SYNC: AtomicBool = AtomicBool::new(false);

/// Test-only injection for an occupied destination appearing after the restore
/// pre-check. The recovery entry and its staged bytes must stay available.
#[cfg(test)]
static FAIL_RESTORE_PUBLISH: AtomicBool = AtomicBool::new(false);

/// Test-only injection for a destination-directory flush that fails after the
/// rename fallback moved the bytes. The rename is visible, so the entry must
/// stay recorded and the caller must not be told the restore failed.
#[cfg(test)]
static FAIL_RESTORE_SYNC: AtomicBool = AtomicBool::new(false);

/// Test-only injection for the pre-stage restore probe. A denied probe must
/// refuse the destructive operation before the original moves.
#[cfg(test)]
static FAIL_RESTORE_PROBE: AtomicBool = AtomicBool::new(false);

#[derive(Clone)]
struct Entry {
    original: PathBuf,
    root: PathBuf,
    staged: PathBuf,
    metadata: PathBuf,
    dir: Arc<Dir>,
    quarantine: Arc<Dir>,
}

static ENTRIES: OnceLock<Mutex<HashMap<String, Entry>>> = OnceLock::new();

fn entries() -> &'static Mutex<HashMap<String, Entry>> {
    ENTRIES.get_or_init(|| Mutex::new(HashMap::new()))
}

static ROOT_HANDLES: OnceLock<Mutex<HashMap<PathBuf, Arc<Dir>>>> = OnceLock::new();

fn root_handles() -> &'static Mutex<HashMap<PathBuf, Arc<Dir>>> {
    ROOT_HANDLES.get_or_init(|| Mutex::new(HashMap::new()))
}

static QUARANTINE_HANDLES: OnceLock<Mutex<HashMap<PathBuf, Arc<Dir>>>> = OnceLock::new();

fn quarantine_handles() -> &'static Mutex<HashMap<PathBuf, Arc<Dir>>> {
    QUARANTINE_HANDLES.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Reuse one verified quarantine handle per canonical root. A recovery entry
/// keeps the handle it staged with, so a long-lived agent does not open one
/// descriptor per record. A cached handle is reused only while the reserved
/// name still resolves to it.
fn quarantine_handle(dir: &Dir, root: &Path, create: bool) -> std::io::Result<Arc<Dir>> {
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
fn same_directory(left: &Dir, right: &Dir) -> bool {
    let metadata = |dir: &Dir| dir.open(Path::new(".")).and_then(|file| file.metadata());
    let (Ok(left), Ok(right)) = (metadata(left), metadata(right)) else {
        return false;
    };
    left.dev() == right.dev() && left.ino() == right.ino()
}

/// Reuse one handle per canonical root. Reopening a configured path lets a
/// symlink swapped in later redirect a write or a recovery outside that root.
fn trusted_root_dir(root: &Path) -> Result<Arc<Dir>, Value> {
    if let Some(handle) = root_handles()
        .lock()
        .ok()
        .and_then(|handles| handles.get(root).cloned())
    {
        return Ok(handle);
    }
    let opened = Dir::open_ambient_dir(root, ambient_authority())
        .map_err(|cause| pre_stage_failed(format!("cannot open write root: {cause}")))?;
    let handle = Arc::new(opened);
    let mut handles = root_handles()
        .lock()
        .map_err(|_| error("internal", "root handle cache was poisoned".to_owned()))?;
    Ok(handles.entry(root.to_owned()).or_insert(handle).clone())
}

fn ttl() -> Duration {
    #[cfg(debug_assertions)]
    if let Ok(text) = std::env::var("PHOTREZ_DESTRUCTIVE_TTL_MS")
        && let Ok(ms) = text.parse::<u64>()
    {
        return Duration::from_millis(ms);
    }
    TOKEN_TTL
}

pub fn is_destructive(tool: &str) -> bool {
    matches!(
        tool,
        "prepare_destructive" | "delete_file" | "overwrite_file" | "restore_quarantine"
    )
}

pub fn is_optional_field(field: &str) -> bool {
    // An omitted token must reach the dedicated confirmation_required response.
    // entry_id and source are required by their operations and stay advertised.
    matches!(field, "confirmation_token")
}

fn error(code: &'static str, message: String) -> Value {
    let next_action = match code {
        "destructive_not_allowed" => {
            "Restart with --allow-destructive to enable destructive operations."
        }
        "confirmation_required" => "Call prepare_destructive and pass its token to this operation.",
        "confirmation_replay" => "Request a new confirmation token for this operation.",
        "confirmation_mismatch" => {
            "The token does not match this operation and path; request a new one."
        }
        "confirmation_expired" => "The confirmation token expired; request a new one.",
        "copy_failed" => "The target is unchanged. Request a new confirmation token and retry.",
        "recovery_failed" => {
            "The file was not changed. Call restore_quarantine with the entry_id from the quarantine metadata."
        }
        "output_exists" => {
            "Move the occupying file to a safe location, then call restore_quarantine with the entry_id from the quarantine metadata."
        }
        _ => "Check the request and retry.",
    };
    json!({
        "ok": false,
        "error": {"code": code, "message": message, "next_action": next_action},
    })
}

/// Recovery failed before an entry was recorded. No id can be restored, so
/// the caller must clear the blocking path and obtain a new token.
fn pre_stage_failed(message: String) -> Value {
    let mut response = error("recovery_failed", message);
    if let Some(object) = response.get_mut("error").and_then(Value::as_object_mut) {
        object.insert(
            "next_action".to_owned(),
            Value::from(
                "No recovery entry was created. Clear the blocking quarantine path or resolve the storage error, then request a new confirmation token and retry.",
            ),
        );
    }
    response
}

/// The overwrite probe runs before `consume`, so an unused token is still
/// valid. Tell the caller it may retry with the same unexpired token.
fn pre_consume_failed(message: String) -> Value {
    let mut response = pre_stage_failed(message);
    if let Some(object) = response.get_mut("error").and_then(Value::as_object_mut) {
        object.insert(
            "next_action".to_owned(),
            Value::from(
                "No recovery entry was created. Clear the blocking quarantine path or resolve the storage error, then retry with the same unexpired confirmation token.",
            ),
        );
    }
    response
}

fn ok(operation: &str, result: Value) -> Value {
    json!({"ok": true, "operation": operation, "result": result})
}

// A restore failure must name its recovery entry. There is no operation to
// list pending entries, so the caller cannot rediscover the id on its own.
fn with_recovery_id(mut response: Value, entry_id: &str) -> Value {
    if let Some(object) = response.get_mut("error").and_then(Value::as_object_mut) {
        object.insert("entry_id".to_owned(), Value::from(entry_id));
    }
    response
}

/// Quote a path for display inside a shell command. Paths made only of
/// shell-safe characters stay bare. POSIX shells get single quotes with
/// embedded quotes escaped. Windows shells (`cmd.exe`, PowerShell) get
/// double quotes following the C runtime argument rules, where an
/// apostrophe needs no escaping. A non-UTF-8 root cannot be named exactly
/// in UTF-8 text and falls back to the lossy display form.
fn shell_quote_path(path: &Path) -> String {
    let owned;
    let text: &str = match path.to_str() {
        Some(text) => text,
        None => {
            owned = path.to_string_lossy().into_owned();
            &owned
        }
    };
    let bare = !text.is_empty()
        && text.bytes().all(|byte| {
            byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.' | b'/' | b':')
        });
    if bare {
        return text.to_owned();
    }
    #[cfg(windows)]
    {
        let mut quoted = String::with_capacity(text.len() + 2);
        quoted.push('"');
        for ch in text.chars() {
            if ch == '"' {
                quoted.push('\\');
            }
            quoted.push(ch);
        }
        if text.ends_with('\\') {
            quoted.push('\\');
        }
        quoted.push('"');
        quoted
    }
    #[cfg(not(windows))]
    {
        format!("'{}'", text.replace('\'', "'\\''"))
    }
}

/// A post-stage failure leaves the original in quarantine under `entry_id`.
/// Plain CLI output prints only `next_action`, so the id and a runnable
/// restore command must appear there as well as in the structured
/// `entry_id` field. The command needs `--allow-destructive` and the
/// applicable `--write-root`, or a fresh CLI process rejects it or cannot
/// find the record.
fn post_stage_failed(response: Value, entry_id: &str, write_root: &Path) -> Value {
    let mut response = with_recovery_id(response, entry_id);
    if let Some(object) = response.get_mut("error").and_then(Value::as_object_mut) {
        object.insert(
            "next_action".to_owned(),
            Value::from(format!(
                "The original is staged. Run `photrez-agent restore-quarantine --entry-id {entry_id} --allow-destructive --write-root {}` to put it back.",
                shell_quote_path(write_root)
            )),
        );
    }
    response
}

/// The replacement link exists, but flushing its directory entry failed. The
/// target already holds the new bytes, so this is not a failed write and no
/// rollback runs: the previous file stays staged under `entry_id`.
fn published_not_durable(cause: &std::io::Error, entry_id: &str, target: &Path) -> Value {
    let mut response = error(
        "published",
        format!("the replacement is visible but not durable yet: {cause}"),
    );
    if let Some(object) = response.get_mut("error").and_then(Value::as_object_mut) {
        object.insert("entry_id".to_owned(), Value::from(entry_id));
        object.insert(
            "output_path".to_owned(),
            Value::from(target.to_string_lossy().into_owned()),
        );
        object.insert(
            "next_action".to_owned(),
            Value::from(format!(
                "Do not retry the write; {target:?} already holds the replacement. The previous file stays recoverable with entry_id {entry_id} after the storage error is resolved.",
            )),
        );
    }
    response
}

/// The replacement was published through the bound parent handle, but the
/// reported target path no longer names it (the destination directory
/// moved during the overwrite). No rollback runs: the previous file stays
/// staged under `entry_id`, and the caller must locate the moved
/// destination instead of retrying at the stale path.
fn published_unconfirmed(entry_id: &str, target: &Path) -> Value {
    let mut response = error(
        "published_unconfirmed",
        format!(
            "the replacement was published, but {target:?} may no longer name it after the destination directory moved"
        ),
    );
    if let Some(object) = response.get_mut("error").and_then(Value::as_object_mut) {
        object.insert("entry_id".to_owned(), Value::from(entry_id));
        object.insert(
            "next_action".to_owned(),
            Value::from(format!(
                "Do not retry the write; locate the moved destination directory to find the replacement. The previous file stays recoverable with entry_id {entry_id}."
            )),
        );
    }
    response
}

/// The staged file reached its original name but the destination entry could
/// not be flushed. The bytes are at the original path, so report that state
/// instead of a failed restore, and keep the record so a crash that drops the
/// entry still has a pointer to the staged name.
fn restored_not_durable(cause: &std::io::Error, entry_id: &str, original: &Path) -> Value {
    let mut response = error(
        "restored_not_durable",
        format!("the file is at its original path but the entry is not durable yet: {cause}"),
    );
    if let Some(object) = response.get_mut("error").and_then(Value::as_object_mut) {
        object.insert("entry_id".to_owned(), Value::from(entry_id));
        object.insert(
            "output_path".to_owned(),
            Value::from(original.to_string_lossy().into_owned()),
        );
        object.insert(
            "next_action".to_owned(),
            Value::from(format!(
                "Do not retry the restore; {original:?} already holds the file. The recovery record stays until the storage error is resolved."
            )),
        );
    }
    response
}

fn write_failed(
    write_error: &std::io::Error,
    rollback: Result<PathBuf, Value>,
    entry_id: &str,
) -> Value {
    let mut response = error(
        "write_failed",
        format!("cannot write target: {write_error}"),
    );
    let Some(object) = response.get_mut("error").and_then(Value::as_object_mut) else {
        return response;
    };
    match rollback {
        Ok(_) => {
            object.insert("rolled_back".to_owned(), Value::Bool(true));
        }
        Err(value) => {
            let code = value
                .get("error")
                .and_then(|error| error.get("code"))
                .and_then(Value::as_str)
                .unwrap_or("");
            let detail = value
                .get("error")
                .and_then(|error| error.get("message"))
                .and_then(Value::as_str)
                .unwrap_or("unknown recovery error");
            if code == "published_unconfirmed" {
                // The rollback published the original through the rename
                // fallback but its path could not be confirmed, so the
                // staged name is already gone: preserve that outcome and
                // its guidance instead of telling the caller to retry
                // recovery by id.
                return value;
            }
            if code == "restored_not_durable" {
                // The original is back at its path, so this is not a failed
                // rollback: only the flush is missing. Keep the record and tell
                // the caller not to retry the overwrite.
                object.insert("rolled_back".to_owned(), Value::Bool(true));
                object.insert("durable".to_owned(), Value::Bool(false));
                object.insert(
                    "message".to_owned(),
                    Value::from(format!(
                        "cannot write target: {write_error}; the original is back at its path but is not durable yet: {detail}"
                    )),
                );
                object.insert(
                    "next_action".to_owned(),
                    Value::from(format!(
                        "Do not retry the overwrite; the original file is back in place. The recovery record stays with entry_id {entry_id} until the storage error is resolved."
                    )),
                );
                object.insert("entry_id".to_owned(), Value::from(entry_id));
                return response;
            }
            object.insert(
                "message".to_owned(),
                Value::from(format!(
                    "cannot write target: {write_error}; rollback failed: {detail}"
                )),
            );
            object.insert(
                "next_action".to_owned(),
                Value::from(format!(
                    "Call restore_quarantine with entry_id {entry_id} to retry recovery."
                )),
            );
            object.insert("rolled_back".to_owned(), Value::Bool(false));
            object.insert("entry_id".to_owned(), Value::from(entry_id));
        }
    }
    response
}

fn inside(path: &Path, roots: &[PathBuf]) -> bool {
    roots.iter().any(|root| path.starts_with(root))
}

/// Sidecars and token ledgers store paths as JSON strings. `to_str` is the
/// lossless form: when it returns `Some`, `PathBuf::from` rebuilds the same
/// native path. Reject other paths before recording or authorizing them.
fn lossless_path_text(path: &Path) -> Option<&str> {
    path.to_str()
}

fn canonical_in(path: &str, roots: &[PathBuf]) -> Result<PathBuf, Value> {
    let raw = PathBuf::from(path);
    let resolved = match fs::canonicalize(&raw) {
        Ok(path) => path,
        Err(_) => {
            let absolute = if raw.is_absolute() {
                raw.clone()
            } else {
                std::env::current_dir()
                    .map(|dir| dir.join(&raw))
                    .map_err(|e| error("invalid_input", format!("cannot resolve path: {e}")))?
            };
            let parent = absolute
                .parent()
                .ok_or_else(|| error("invalid_input", format!("path has no parent: {path}")))?;
            let canonical_parent = fs::canonicalize(parent).map_err(|_| {
                error(
                    "invalid_input",
                    format!("path does not exist or cannot be resolved: {path}"),
                )
            })?;
            canonical_parent.join(
                absolute
                    .file_name()
                    .ok_or_else(|| error("invalid_input", format!("path has no name: {path}")))?,
            )
        }
    };
    let canonical_roots: Vec<PathBuf> = roots
        .iter()
        .filter_map(|root| fs::canonicalize(root).ok())
        .collect();
    if !inside(&resolved, &canonical_roots) {
        return Err(error(
            "path_outside_root",
            format!("path is outside the configured roots: {path}"),
        ));
    }
    Ok(resolved)
}

/// Select the write root that contains `path`. Pick the deepest canonical match
/// when roots are nested, so staging stays on the target filesystem. Raw
/// argument depth is not enough: two arguments with different spellings can
/// resolve to nested paths in the other order.
fn select_write_root<'a>(path: &Path, roots: &'a [PathBuf]) -> Result<&'a PathBuf, Value> {
    roots
        .iter()
        .filter_map(|root| {
            let canonical = fs::canonicalize(root).ok()?;
            path.starts_with(&canonical)
                .then_some((canonical.components().count(), root))
        })
        .max_by_key(|(depth, _)| *depth)
        .map(|(_, root)| root)
        .ok_or_else(|| {
            error(
                "path_outside_root",
                "no write root contains the path".to_owned(),
            )
        })
}

/// Canonical root used to open the capability directory. The canonical form
/// also matches the paths returned by `canonical_in`.
fn write_root_for(path: &Path, roots: &[PathBuf]) -> Result<PathBuf, Value> {
    fs::canonicalize(select_write_root(path, roots)?).map_err(|_| {
        error(
            "path_outside_root",
            "no write root contains the path".to_owned(),
        )
    })
}

#[cfg(test)]
fn quarantine_root_for(path: &Path, roots: &[PathBuf]) -> Result<PathBuf, Value> {
    Ok(select_write_root(path, roots)?.join(QUARANTINE_DIR))
}

/// Open a capability restricted to the authorized write root. Every later
/// filesystem call uses a path relative to this handle, so a symlink cannot
/// redirect a write outside the root.
fn root_dir_for(path: &Path, roots: &[PathBuf]) -> Result<(Arc<Dir>, PathBuf, PathBuf), Value> {
    // Exclude quarantine subtrees of every configured root before the
    // deepest root wins: a root configured inside another root's
    // quarantine would otherwise reframe a recovery file as ordinary.
    for root in roots {
        if let Ok(canonical) = fs::canonicalize(root) {
            let quarantine = canonical.join(QUARANTINE_DIR);
            if path.starts_with(&quarantine) {
                return Err(error(
                    "invalid_input",
                    "quarantine files cannot be destructive targets".to_owned(),
                ));
            }
        }
    }
    let root = write_root_for(path, roots)?;
    let relative = path.strip_prefix(&root).map_err(|_| {
        error(
            "path_outside_root",
            "path is outside the configured roots".to_owned(),
        )
    })?;
    if relative.as_os_str().is_empty() {
        return Err(error(
            "invalid_input",
            "path is a root directory".to_owned(),
        ));
    }
    if relative.starts_with(Path::new(QUARANTINE_DIR)) {
        return Err(error(
            "invalid_input",
            "quarantine files cannot be destructive targets".to_owned(),
        ));
    }
    let dir = trusted_root_dir(&root)?;
    Ok((dir, root, relative.to_owned()))
}

/// Open a directory as a handle that `sync_all` accepts. The open itself
/// enforces the entry type, so a substituted file or FIFO is refused instead
/// of being opened and waited on. cap-std opens directories with `O_PATH` on
/// Linux, and `fsync` on that descriptor fails with `EBADF`, so reopen the
/// directory through the handle before syncing.
#[cfg(unix)]
fn open_directory_for_sync(path: &Path) -> std::io::Result<std::fs::File> {
    let dir = Dir::open_ambient_dir(path, ambient_authority())?;
    dir.open(Path::new(".")).map(|file| file.into_std())
}

/// Make a directory entry durable. The path comes from this process's own
/// canonical write root, never from caller text.
#[cfg(unix)]
fn sync_directory(path: &Path) -> std::io::Result<()> {
    open_directory_for_sync(path)?.sync_all()
}

/// Flush the two directory entries a completed stage changes. The rename has
/// already happened, so a failure is reported with the id the caller needs.
fn sync_staged_directories(source_parent: &Path, quarantine: &Path) -> std::io::Result<()> {
    #[cfg(test)]
    if FAIL_STAGE_SYNC.swap(false, Ordering::SeqCst) {
        return Err(std::io::Error::other("injected stage sync failure"));
    }
    #[cfg(unix)]
    {
        sync_directory(source_parent)?;
        sync_directory(quarantine)
    }
    #[cfg(not(unix))]
    {
        let _ = (source_parent, quarantine);
        Ok(())
    }
}

/// Make the directory entry for `relative` durable through the retained root
/// handle, so a rename cannot redirect the flush between the check and the
/// sync.
#[cfg(unix)]
fn sync_parent_entry(dir: &Dir, relative: &Path) -> std::io::Result<()> {
    let parent = relative
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let parent_dir = dir.open_dir(parent)?;
    // Reopen through the handle: cap-std directory handles are `O_PATH` on
    // Linux, and `fsync` on that descriptor returns `EBADF`.
    parent_dir.open(Path::new("."))?.into_std().sync_all()
}

#[cfg(not(unix))]
fn sync_parent_entry(_dir: &Dir, _relative: &Path) -> std::io::Result<()> {
    Ok(())
}

/// Flush the directory behind one already-open handle. The restore retry
/// uses this instead of reopening the parent by pathname, so a parent
/// renamed during the check cannot redirect the flush to a different
/// directory than the one that was identity-checked.
#[cfg(unix)]
fn sync_dir_handle(dir: &Dir) -> std::io::Result<()> {
    dir.open(Path::new("."))?.into_std().sync_all()
}

#[cfg(not(unix))]
fn sync_dir_handle(_dir: &Dir) -> std::io::Result<()> {
    Ok(())
}

/// Recreate the parent chain for a restore and flush each new directory's own
/// entry in its parent. Flushing a directory does not make that directory's
/// entry durable in its parent, so a crash could lose a recreated ancestor
/// after the staged copy is removed. An existing component is left alone.
///
/// A recreated parent starts owner-only: the file being restored may have
/// been private only because its parent was, and a default-mode parent
/// would publish it to every account that can reach the root.
fn create_durable_parents(root: &Dir, _root_path: &Path, relative: &Path) -> std::io::Result<()> {
    let Some(parent) = relative
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    else {
        return Ok(());
    };
    #[cfg(windows)]
    let root_handle = root.try_clone()?.into_std_file();
    #[cfg(unix)]
    let mut handle = root.try_clone()?;
    let mut current = PathBuf::new();
    for component in parent.components() {
        current.push(component);
        #[cfg(unix)]
        {
            let std::path::Component::Normal(name) = component else {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "restore parent components must be plain names",
                ));
            };
            let name = name.to_str().ok_or_else(|| {
                std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "restore parent name is not valid Unicode",
                )
            })?;
            // create_private_dir distinguishes a fresh directory from an
            // existing entry. Only a fresh one gets its inherited ACL
            // cleared; an existing component is left alone apart from the
            // durability flush, which a retry may still owe from the
            // attempt that created it.
            let created = crate::unix_policy::create_private_dir(&handle, name)?;
            if !root.symlink_metadata(&current)?.file_type().is_dir() {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::AlreadyExists,
                    format!("{} is not a directory", current.display()),
                ));
            }
            if created {
                // A default ACL on the parent copies to the new entry
                // and outranks the 0700 mode on macOS, so clear any
                // inherited access before the directory is used.
                let fresh = handle.open(name)?;
                crate::unix_policy::clear_access_acl(&fresh)?;
            }
            durable_new_directory(root, &current)?;
            handle = handle.open_dir(name)?;
            continue;
        }
        #[cfg(not(unix))]
        match root.create_dir(&current) {
            Ok(()) => {
                #[cfg(windows)]
                {
                    // Pin the new entry through the capability handle first,
                    // then restrict it through a WRITE_DAC handle by path,
                    // mirroring secure_private_dir.
                    let _pinned = root.open_dir(&current)?;
                    let dir_handle = open_for_dacl(&_root_path.join(&current))?;
                    replacement_dacl::restrict_to_owner(&dir_handle, &root_handle)?;
                }
                durable_new_directory(root, &current)?;
            }
            Err(cause) if cause.kind() == std::io::ErrorKind::AlreadyExists => {
                if !root.symlink_metadata(&current)?.file_type().is_dir() {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::AlreadyExists,
                        format!("{} is not a directory", current.display()),
                    ));
                }
            }
            Err(cause) => return Err(cause),
        }
    }
    Ok(())
}

#[cfg(unix)]
fn durable_new_directory(root: &Dir, path: &Path) -> std::io::Result<()> {
    sync_parent_entry(root, path)
}

#[cfg(not(unix))]
fn durable_new_directory(_root: &Dir, _path: &Path) -> std::io::Result<()> {
    Ok(())
}

/// Create a file exclusively under `dir`. A second call at the same path fails
/// instead of replacing a file another writer published there.
fn create_new_file(dir: &Dir, path: &Path) -> std::io::Result<cap_std::fs::File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    dir.open_with(path, &options)
}

/// Make a working directory private to the account running the agent.
///
/// The token and quarantine directories hold records the agent treats as its
/// own. If another principal can create or replace an entry there, the agent
/// cannot tell its record from a substituted one. Reject a write root or
/// working directory that another account owns, including a foreign write root
/// used by a privileged agent, then remove inherited access before any record
/// exists.
///
/// The write root is checked before `create` can add a directory, so a refused
/// root is left untouched. Returns the checked handle. Callers must use it for
/// every later record operation, so a second lookup of the name cannot resolve
/// another directory. The directory name is opened without following a symlink
/// in its final component, and the policy is applied through that same handle.
#[cfg(unix)]
fn secure_private_dir(dir: &Dir, _root: &Path, name: &str, create: bool) -> std::io::Result<Dir> {
    use cap_std::fs::{MetadataExt, PermissionsExt};
    let agent = crate::unix_policy::effective_uid();
    if dir.open(Path::new("."))?.metadata()?.uid() != agent {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "write root is owned by another principal",
        ));
    }
    if create {
        let _created = crate::unix_policy::create_private_dir(dir, name)?;
    }
    let private = open_dir_nofollow(dir, name)?;
    let handle = private.open(Path::new("."))?;
    if handle.metadata()?.uid() != agent {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "working directory is owned by another principal",
        ));
    }
    crate::unix_policy::clear_access_acl(&handle)?;
    handle.set_permissions(cap_std::fs::Permissions::from_mode(0o700))?;
    Ok(private)
}

#[cfg(unix)]
fn open_dir_nofollow(dir: &Dir, name: &str) -> std::io::Result<Dir> {
    use cap_std::fs::OpenOptionsExt;
    let mut options = OpenOptions::new();
    options
        .read(true)
        .custom_flags(crate::unix_policy::NO_FOLLOW | crate::unix_policy::DIRECTORY);
    let file = dir.open_with(name, &options)?.into_std();
    if !file.metadata()?.is_dir() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "working directory is not a plain directory",
        ));
    }
    Ok(Dir::from_std_file(file))
}

#[cfg(windows)]
fn open_for_dacl(path: &Path) -> std::io::Result<std::fs::File> {
    use std::os::windows::fs::OpenOptionsExt;
    const READ_CONTROL: u32 = 0x0002_0000;
    const WRITE_DAC: u32 = 0x0004_0000;
    const FILE_SHARE_READ: u32 = 0x1;
    const FILE_SHARE_WRITE: u32 = 0x2;
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    std::fs::OpenOptions::new()
        .access_mode(READ_CONTROL | WRITE_DAC)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)
}

#[cfg(windows)]
fn open_dir_nofollow(dir: &Dir, name: &str) -> std::io::Result<Dir> {
    use cap_std::fs::OpenOptionsExt;
    use std::os::windows::fs::MetadataExt;
    const FILE_SHARE_READ: u32 = 0x1;
    const FILE_SHARE_WRITE: u32 = 0x2;
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    let mut options = OpenOptions::new();
    options
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT);
    let file = dir.open_with(name, &options)?.into_std();
    let metadata = file.metadata()?;
    if !metadata.is_dir() || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "working directory is a reparse point or not a directory",
        ));
    }
    Ok(Dir::from_std_file(file))
}

#[cfg(windows)]
fn secure_private_dir(dir: &Dir, root: &Path, name: &str, create: bool) -> std::io::Result<Dir> {
    let root_handle = dir.try_clone()?.into_std_file();
    // A foreign root must not gain a working directory it later refuses. Check
    // the root through its handle before creating anything.
    let mut just_created = false;
    if create {
        replacement_dacl::require_agent_owner(&root_handle)?;
        match dir.create_dir(name) {
            Ok(()) => just_created = true,
            Err(cause) if cause.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(cause) => return Err(cause),
        }
    }
    // Pin the entry through the capability handle first. cap-std opens
    // directories without delete sharing, so the name cannot be swapped before
    // the security handle resolves it.
    let private = open_dir_nofollow(dir, name)?;
    let target = open_for_dacl(&root.join(name))?;
    if just_created {
        // No staged entries can exist in a directory this call created, so
        // setting its DACL propagates nothing.
        replacement_dacl::restrict_to_owner(&target, &root_handle)?;
    } else if !replacement_dacl::is_owner_only_protected(&target, &root_handle)? {
        // An existing directory is verified, never re-secured: setting its
        // inheritable ACE would propagate to the staged originals inside
        // and rewrite their inherited ACEs, changing the access policy a
        // later restore publishes. Refuse instead.
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "existing working directory is not owner-only protected; refusing to change staged entries",
        ));
    }
    Ok(private)
}

#[cfg(not(any(unix, windows)))]
fn secure_private_dir(
    _dir: &Dir,
    _root: &Path,
    _name: &str,
    _create: bool,
) -> std::io::Result<Dir> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "cannot verify a private working directory on this platform",
    ))
}

/// Create the replacement temp with owner-only access. The quarantine
/// directory can carry a default ACL that grants other users read access; the
/// target policy is applied from the staged file only after the copy, and it
/// must not widen access that existed while the temp was being written.
#[cfg(unix)]
fn create_replacement_file(dir: &Dir, path: &Path) -> std::io::Result<cap_std::fs::File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true).mode(0o600);
    let file = dir.open_with(path, &options)?;
    // Remove the inherited entries through the descriptor while the file is
    // still empty. Mode bits only mask a named entry, they do not remove it.
    if let Err(cause) = crate::unix_policy::clear_access_acl(&file) {
        drop(file);
        let _ = dir.remove_file(path);
        return Err(cause);
    }
    Ok(file)
}

#[cfg(not(unix))]
fn create_replacement_file(dir: &Dir, path: &Path) -> std::io::Result<cap_std::fs::File> {
    create_new_file(dir, path)
}

/// Read the replaced file's owner, mode, and access ACL through one handle.
///
/// Reading them through the retained directory handle keeps the values bound to
/// the file that staging later moves. A pathname lookup here could follow a
/// swap that the staging step never sees.
#[cfg(unix)]
fn read_replacement_policy(
    dir: &Dir,
    relative: &Path,
) -> std::io::Result<(u32, u32, u32, Option<crate::unix_policy::AccessAcl>)> {
    use cap_std::fs::MetadataExt;
    // The ACL needs an open descriptor. A write-only or unreadable target has
    // no portable metadata-only open, so an overwrite of it is refused rather
    // than published with an unverified access policy. The open must not block
    // on a FIFO swapped in after validation; the regular-file check below runs
    // on the opened handle.
    let file = open_source_nonblocking(dir, relative)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "overwrite_file requires a regular file target",
        ));
    }
    let acl = crate::unix_policy::read_access_acl(&file)?;
    // The mode, owner, and ACL must come from one coherent state: a
    // writer with the file open can change the mode and remove the ACL
    // between reads, and combining the old mode with the new (absent)
    // ACL would widen access. Re-read the metadata and refuse when it
    // moved; the staged original stays recoverable by ID.
    let after = file.metadata()?;
    if (after.mode(), after.uid(), after.gid()) != (metadata.mode(), metadata.uid(), metadata.gid())
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "target policy changed while it was being read",
        ));
    }
    Ok((metadata.mode(), metadata.uid(), metadata.gid(), acl))
}

/// Apply the replaced file's owner, mode, and access ACL to the replacement.
///
/// A new file's group comes from the creating process or the parent directory,
/// so copying only the mode can hand the replacement to a different group. An
/// extended ACL can also make the group mode bits a mask rather than the
/// owning group's access; without it those bits would grant that group more.
/// The owner change clears the set-user-ID and set-group-ID bits, so the mode
/// is applied again afterwards. Every change goes through the replacement's
/// descriptor, and a failure refuses the write before any replacement bytes
/// exist.
#[cfg(unix)]
fn preserve_replacement_policy(
    file: &cap_std::fs::File,
    mode: u32,
    uid: u32,
    gid: u32,
    acl: Option<&crate::unix_policy::AccessAcl>,
) -> std::io::Result<()> {
    use cap_std::fs::{MetadataExt, PermissionsExt};
    use std::os::fd::AsRawFd;
    let current = file.metadata()?;
    if (current.uid(), current.gid()) != (uid, gid) {
        crate::unix_policy::apply_owner(file.as_raw_fd(), uid, gid)?;
    }
    // Set-user-ID/set-group-ID bits belong to the original executable,
    // not to these replacement bytes, so they never carry over.
    let mode = mode & 0o777;
    match acl {
        Some(acl) => {
            file.set_permissions(cap_std::fs::Permissions::from_mode(mode))?;
            crate::unix_policy::apply_access_acl(file, acl)?;
        }
        None => {
            // A target without an ACL still needs enforcement: the temp may
            // inherit a default ACL from the quarantine directory, and mode
            // bits only change its mask, not its named entries.
            crate::unix_policy::clear_access_acl(file)?;
            file.set_permissions(cap_std::fs::Permissions::from_mode(mode))?;
        }
    }
    Ok(())
}

/// Copy the replaced file's DACL onto the replacement temp on Windows.
///
/// The temp is created in the quarantine directory, so without this it
/// inherits that directory's access instead of the target's. The DACL is set
/// protected: the copied entries already include everything the target
/// inherited, and parent inheritance must not add access the target denied.
#[cfg(windows)]
mod replacement_dacl {
    #![allow(unsafe_code)]
    // SAFETY: only named-object DACL calls; every buffer is owned here and the
    // descriptor is freed before the call returns.

    use std::ffi::{OsStr, c_void};
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::io::AsRawHandle;
    use std::path::Path;
    use std::ptr;

    type Sid = *mut c_void;

    const ERROR_SUCCESS: u32 = 0;
    const SE_FILE_OBJECT: u32 = 1;
    const OWNER_SECURITY_INFORMATION: u32 = 0x0000_0001;
    const DACL_SECURITY_INFORMATION: u32 = 0x0004;
    const LABEL_SECURITY_INFORMATION: u32 = 0x10;
    const PROTECTED_DACL_SECURITY_INFORMATION: u32 = 0x8000_0000;
    const TOKEN_QUERY: u32 = 0x0008;
    // `TokenOwner` and `TokenUser` information classes.
    const TOKEN_OWNER_CLASS: u32 = 4;
    const TOKEN_USER_CLASS: u32 = 1;
    const ACL_REVISION: u32 = 2;
    // `OBJECT_INHERIT_ACE | CONTAINER_INHERIT_ACE`: entries created below the
    // directory inherit the same owner-only grant.
    const OWNER_ONLY_INHERIT: u32 = 0x3;
    const GENERIC_ALL: u32 = 0x1000_0000;
    // One access-allowed ACE plus the ACL header fits well inside this buffer.
    const ACL_STORAGE_WORDS: usize = 128;
    // `SE_DACL_PROTECTED` bit of `SECURITY_DESCRIPTOR.Control`.
    const SE_DACL_PROTECTED: u16 = 0x1000;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn LocalFree(memory: *mut c_void) -> *mut c_void;
        fn GetCurrentProcess() -> *mut c_void;
        fn CloseHandle(handle: *mut c_void) -> i32;
    }

    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn OpenProcessToken(
            process: *mut c_void,
            desired_access: u32,
            token: *mut *mut c_void,
        ) -> i32;
        fn GetTokenInformation(
            token: *mut c_void,
            info_class: u32,
            info: *mut c_void,
            length: u32,
            returned: *mut u32,
        ) -> i32;
        fn GetLengthSid(sid: Sid) -> u32;
        fn CopySid(length: u32, destination: *mut c_void, source: Sid) -> i32;
        fn GetNamedSecurityInfoW(
            name: *mut u16,
            object_type: u32,
            security_info: u32,
            owner: *mut Sid,
            group: *mut Sid,
            dacl: *mut *mut c_void,
            sacl: *mut *mut c_void,
            descriptor: *mut *mut c_void,
        ) -> u32;
        fn SetNamedSecurityInfoW(
            name: *mut u16,
            object_type: u32,
            security_info: u32,
            owner: Sid,
            group: Sid,
            dacl: *const c_void,
            sacl: *const c_void,
        ) -> u32;
        #[cfg(test)]
        fn ConvertStringSidToSidW(value: *const u16, sid: *mut Sid) -> i32;
        fn GetSecurityDescriptorSacl(
            security_descriptor: *const c_void,
            present: *mut i32,
            sacl: *mut *mut c_void,
            defaulted: *mut i32,
        ) -> i32;
        #[cfg(test)]
        fn LookupPrivilegeValueW(system: *const u16, name: *const u16, luid: *mut u64) -> i32;
        #[cfg(test)]
        fn AdjustTokenPrivileges(
            token: *mut c_void,
            disable_all: i32,
            new_state: *const c_void,
            buffer_length: u32,
            previous_state: *mut c_void,
            return_length: *mut u32,
        ) -> i32;
        fn InitializeAcl(acl: *mut c_void, length: u32, revision: u32) -> i32;
        fn AddAccessAllowedAceEx(
            acl: *mut c_void,
            revision: u32,
            ace_flags: u32,
            access_mask: u32,
            sid: Sid,
        ) -> i32;
        fn EqualSid(a: Sid, b: Sid) -> i32;
        fn GetSecurityInfo(
            handle: *mut c_void,
            object_type: u32,
            security_info: u32,
            owner: *mut Sid,
            group: *mut Sid,
            dacl: *mut *mut c_void,
            sacl: *mut *mut c_void,
            descriptor: *mut *mut c_void,
        ) -> u32;
        fn SetSecurityInfo(
            handle: *mut c_void,
            object_type: u32,
            security_info: u32,
            owner: Sid,
            group: Sid,
            dacl: *const c_void,
            sacl: *const c_void,
        ) -> u32;
    }

    fn wide(path: &Path) -> Vec<u16> {
        OsStr::new(path.as_os_str())
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    /// The descriptor owns the DACL, so it must outlive every use of `dacl`.
    struct Descriptor(*mut c_void);

    impl Drop for Descriptor {
        fn drop(&mut self) {
            unsafe { LocalFree(self.0) };
        }
    }

    fn error(code: u32) -> std::io::Error {
        std::io::Error::from_raw_os_error(code as i32)
    }

    /// Read `path`'s DACL into a descriptor that must stay alive while the
    /// returned pointer is used. Test-only: production reads go through
    /// `read_handle_dacl` on an already-open file.
    #[cfg(test)]
    fn read_dacl(path: &Path) -> std::io::Result<(Descriptor, *mut c_void)> {
        let mut name = wide(path);
        let mut dacl: *mut c_void = ptr::null_mut();
        let mut descriptor: *mut c_void = ptr::null_mut();
        let status = unsafe {
            GetNamedSecurityInfoW(
                name.as_mut_ptr(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION,
                ptr::null_mut(),
                ptr::null_mut(),
                &mut dacl,
                ptr::null_mut(),
                &mut descriptor,
            )
        };
        if status != ERROR_SUCCESS {
            return Err(error(status));
        }
        Ok((Descriptor(descriptor), dacl))
    }

    /// Read `path`'s mandatory integrity label ACL into a descriptor that
    /// must stay alive while the returned pointer is used. The label is
    /// the SACL of the returned descriptor: the ppSacl slot itself is
    /// only filled for SACL_SECURITY_INFORMATION, which needs a
    /// privilege the agent does not hold. Test-only: production reads go
    /// through `read_handle_label`.
    #[cfg(test)]
    fn read_label(path: &Path) -> std::io::Result<(Descriptor, *mut c_void)> {
        let mut name = wide(path);
        let mut descriptor: *mut c_void = ptr::null_mut();
        let status = unsafe {
            GetNamedSecurityInfoW(
                name.as_mut_ptr(),
                SE_FILE_OBJECT,
                LABEL_SECURITY_INFORMATION,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                &mut descriptor,
            )
        };
        if status != ERROR_SUCCESS {
            return Err(error(status));
        }
        let mut present: i32 = 0;
        let mut sacl: *mut c_void = ptr::null_mut();
        let mut defaulted: i32 = 0;
        if unsafe { GetSecurityDescriptorSacl(descriptor, &mut present, &mut sacl, &mut defaulted) }
            == 0
        {
            return Err(std::io::Error::last_os_error());
        }
        let label = if present != 0 && !sacl.is_null() {
            sacl
        } else {
            ptr::null_mut()
        };
        Ok((Descriptor(descriptor), label))
    }

    fn write_dacl(
        path: &Path,
        dacl: *const c_void,
        label: Option<*mut c_void>,
    ) -> std::io::Result<()> {
        let mut name = wide(path);
        let mut security_info = DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION;
        if label.is_some() {
            security_info |= LABEL_SECURITY_INFORMATION;
        }
        let status = unsafe {
            SetNamedSecurityInfoW(
                name.as_mut_ptr(),
                SE_FILE_OBJECT,
                security_info,
                ptr::null_mut(),
                ptr::null_mut(),
                dacl,
                label.unwrap_or(ptr::null_mut()),
            )
        };
        if status == ERROR_SUCCESS {
            Ok(())
        } else {
            Err(error(status))
        }
    }

    /// Read only `handle`'s owner SID. The descriptor keeps the SID alive.
    fn read_handle_owner(
        handle: *mut c_void,
        object_type: u32,
    ) -> std::io::Result<(Descriptor, Sid)> {
        let mut owner: Sid = ptr::null_mut();
        let mut descriptor: *mut c_void = ptr::null_mut();
        let status = unsafe {
            GetSecurityInfo(
                handle,
                object_type,
                OWNER_SECURITY_INFORMATION,
                &mut owner,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                &mut descriptor,
            )
        };
        if status != ERROR_SUCCESS {
            return Err(error(status));
        }
        Ok((Descriptor(descriptor), owner))
    }

    /// A SID copied into storage owned by this process, so it outlives the
    /// token handle and the `GetTokenInformation` buffer.
    struct OwnedSid(Vec<u32>);

    impl OwnedSid {
        fn as_ptr(&self) -> Sid {
            self.0.as_ptr().cast::<c_void>().cast_mut()
        }
    }

    /// Closes the token handle on every return path.
    struct Handle(*mut c_void);

    impl Drop for Handle {
        fn drop(&mut self) {
            unsafe { CloseHandle(self.0) };
        }
    }

    /// Copy the token's default owner SID while the API buffer is alive. A raw
    /// pointer into a local buffer cannot outlive this call.
    fn token_owner(token: *mut c_void) -> std::io::Result<OwnedSid> {
        // `TOKEN_OWNER` or `TOKEN_USER` starts with one pointer-aligned SID
        // pointer; the buffer is oversized so neither class needs a size query.
        let mut buffer = [0usize; 32];
        let mut returned = 0u32;
        let status = unsafe {
            GetTokenInformation(
                token,
                TOKEN_OWNER_CLASS,
                buffer.as_mut_ptr().cast::<c_void>(),
                std::mem::size_of_val(&buffer) as u32,
                &mut returned,
            )
        };
        if status == 0 {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: the API wrote one pointer-aligned field at the buffer start.
        let owner = unsafe { buffer.as_ptr().read_unaligned() } as Sid;
        if !owner.is_null() {
            return copy_sid(owner);
        }
        // The token has no default owner; fall back to its user SID.
        let status = unsafe {
            GetTokenInformation(
                token,
                TOKEN_USER_CLASS,
                buffer.as_mut_ptr().cast::<c_void>(),
                std::mem::size_of_val(&buffer) as u32,
                &mut returned,
            )
        };
        if status == 0 {
            return Err(std::io::Error::last_os_error());
        }
        let owner = unsafe { buffer.as_ptr().read_unaligned() } as Sid;
        if owner.is_null() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "the process token has no owner",
            ));
        }
        copy_sid(owner)
    }

    fn copy_sid(sid: Sid) -> std::io::Result<OwnedSid> {
        let length = unsafe { GetLengthSid(sid) };
        if length == 0 {
            return Err(std::io::Error::last_os_error());
        }
        // `u32` storage keeps the copy aligned for `EqualSid`.
        let mut storage = vec![0u32; (length as usize).div_ceil(4)];
        let copied = unsafe { CopySid(length, storage.as_mut_ptr().cast::<c_void>(), sid) };
        if copied == 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(OwnedSid(storage))
    }

    /// Default owner SID of the account running this process, taken from its
    /// access token. The process object owner says who created the process; a
    /// launcher can set a different one, and it is not the owner that new files
    /// and directories receive.
    fn process_owner() -> std::io::Result<OwnedSid> {
        let mut token: *mut c_void = ptr::null_mut();
        // SAFETY: the pseudo handle is valid for the process lifetime.
        let opened = unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) };
        if opened == 0 {
            return Err(std::io::Error::last_os_error());
        }
        let token = Handle(token);
        token_owner(token.0)
    }

    /// True when `handle` is owned by the account running the agent. Used to
    /// check a write root before a working directory is created in it.
    pub(super) fn require_agent_owner(handle: &std::fs::File) -> std::io::Result<()> {
        let handle = handle.as_raw_handle().cast::<c_void>();
        let (_descriptor, owner) = read_handle_owner(handle, SE_FILE_OBJECT)?;
        let agent = process_owner()?;
        // SAFETY: both SIDs are live for the duration of the call.
        if unsafe { EqualSid(owner, agent.as_ptr()) } == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "write root is owned by another principal",
            ));
        }
        Ok(())
    }

    /// True when both handles name the same owner SID.
    pub(super) fn same_owner(left: &std::fs::File, right: &std::fs::File) -> std::io::Result<bool> {
        let left_handle = left.as_raw_handle().cast::<c_void>();
        let right_handle = right.as_raw_handle().cast::<c_void>();
        let (_left_descriptor, left_owner) = read_handle_owner(left_handle, SE_FILE_OBJECT)?;
        let (_right_descriptor, right_owner) = read_handle_owner(right_handle, SE_FILE_OBJECT)?;
        // SAFETY: both SIDs are live for the duration of the call.
        Ok(unsafe { EqualSid(left_owner, right_owner) } != 0)
    }

    /// Replace the open directory's DACL with a protected grant for its owner.
    /// A directory owned by another principal is refused: otherwise that
    /// principal could supply the token or recovery record the agent reads.
    /// The owner must also be the account running the agent, so a privileged
    /// agent cannot adopt a foreign write root by rewriting its permissions.
    ///
    /// Both callers hold a read handle to the same entry, and cap-std opens
    /// directories without `FILE_SHARE_DELETE`, so the entry cannot be swapped
    /// between the two handles.
    pub(super) fn restrict_to_owner(
        target: &std::fs::File,
        root: &std::fs::File,
    ) -> std::io::Result<()> {
        let target_handle = target.as_raw_handle().cast::<c_void>();
        let root_handle = root.as_raw_handle().cast::<c_void>();
        let (_target_descriptor, owner) = read_handle_owner(target_handle, SE_FILE_OBJECT)?;
        let (_root_descriptor, root_owner) = read_handle_owner(root_handle, SE_FILE_OBJECT)?;
        let agent_owner = process_owner()?;
        if unsafe { EqualSid(owner, root_owner) } == 0
            || unsafe { EqualSid(owner, agent_owner.as_ptr()) } == 0
        {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "working directory or write root is owned by another principal",
            ));
        }
        let mut storage = [0u32; ACL_STORAGE_WORDS];
        let acl = storage.as_mut_ptr().cast::<c_void>();
        let size = std::mem::size_of_val(&storage) as u32;
        if unsafe { InitializeAcl(acl, size, ACL_REVISION) } == 0 {
            return Err(std::io::Error::last_os_error());
        }
        let added = unsafe {
            AddAccessAllowedAceEx(acl, ACL_REVISION, OWNER_ONLY_INHERIT, GENERIC_ALL, owner)
        };
        if added == 0 {
            return Err(std::io::Error::last_os_error());
        }
        let status = unsafe {
            SetSecurityInfo(
                target_handle,
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                ptr::null_mut(),
                ptr::null_mut(),
                acl,
                ptr::null(),
            )
        };
        if status == ERROR_SUCCESS {
            Ok(())
        } else {
            Err(error(status))
        }
    }

    /// True when `target` already carries exactly the protected
    /// owner-only DACL `restrict_to_owner` would set. Used for existing
    /// working directories: re-setting the DACL on a directory that
    /// already holds staged entries propagates its inheritable ACE to
    /// those children and rewrites their inherited ACEs, changing the
    /// staged original's access policy. Verification changes nothing.
    pub(super) fn is_owner_only_protected(
        target: &std::fs::File,
        root: &std::fs::File,
    ) -> std::io::Result<bool> {
        let target_handle = target.as_raw_handle().cast::<c_void>();
        let root_handle = root.as_raw_handle().cast::<c_void>();
        let (_target_descriptor, owner) = read_handle_owner(target_handle, SE_FILE_OBJECT)?;
        let (_root_descriptor, root_owner) = read_handle_owner(root_handle, SE_FILE_OBJECT)?;
        let agent_owner = process_owner()?;
        if unsafe { EqualSid(owner, root_owner) } == 0
            || unsafe { EqualSid(owner, agent_owner.as_ptr()) } == 0
        {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "working directory or write root is owned by another principal",
            ));
        }
        let mut dacl: *mut c_void = ptr::null_mut();
        let mut descriptor: *mut c_void = ptr::null_mut();
        let status = unsafe {
            GetSecurityInfo(
                target_handle,
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION,
                ptr::null_mut(),
                ptr::null_mut(),
                &mut dacl,
                ptr::null_mut(),
                &mut descriptor,
            )
        };
        if status != ERROR_SUCCESS {
            return Err(error(status));
        }
        let _descriptor_guard = Descriptor(descriptor);
        if dacl.is_null() {
            return Ok(false);
        }
        // `SECURITY_DESCRIPTOR.Control` is the `u16` at offset 2.
        let control = unsafe { (descriptor.cast::<u8>().add(2) as *const u16).read_unaligned() };
        if control & SE_DACL_PROTECTED == 0 {
            return Ok(false);
        }
        // The kernel stores the owner-only grant restrict_to_owner sets as
        // two ACEs: an explicit access-allowed ACE (mask mapped from
        // GENERIC_ALL) plus an inherit-only ACE carrying GENERIC_ALL.
        // Owner-only therefore means: protected, at least one ACE, and
        // every ACE an access-allowed grant to the owner SID with no
        // flags outside the explicit/inherit-only pair just described.
        let bytes = dacl.cast::<u8>();
        let acl_size = unsafe { (bytes.add(2) as *const u16).read_unaligned() } as usize;
        let ace_count = unsafe { (bytes.add(4) as *const u16).read_unaligned() } as usize;
        if ace_count == 0 || acl_size < 8 {
            return Ok(false);
        }
        let mut offset = 8usize;
        for _ in 0..ace_count {
            if offset + 12 > acl_size {
                return Ok(false);
            }
            let ace_type = unsafe { *bytes.add(offset) };
            let ace_flags = unsafe { *bytes.add(offset + 1) } as u32;
            let ace_size =
                unsafe { (bytes.add(offset + 2) as *const u16).read_unaligned() } as usize;
            if ace_size < 12 || offset + ace_size > acl_size {
                return Ok(false);
            }
            // ACCESS_ALLOWED_ACE_TYPE; flags are either none (explicit) or
            // OBJECT_INHERIT|CONTAINER_INHERIT|INHERIT_ONLY (0x0B).
            if ace_type != 0 || (ace_flags != 0 && ace_flags != 0x0B) {
                return Ok(false);
            }
            let ace_sid = unsafe { bytes.add(offset + 8).cast::<c_void>() };
            if unsafe { EqualSid(ace_sid, owner) } == 0 {
                return Ok(false);
            }
            offset += ace_size;
        }
        Ok(offset == acl_size)
    }

    /// Raw DACL bytes of `path` (test helper for propagation checks).
    #[cfg(test)]
    pub(super) fn dacl_bytes(path: &Path) -> std::io::Result<Vec<u8>> {
        let (_descriptor, dacl) = read_dacl(path)?;
        if dacl.is_null() {
            return Ok(Vec::new());
        }
        let size = unsafe { (dacl.cast::<u8>().add(2) as *const u16).read_unaligned() } as usize;
        Ok(unsafe { std::slice::from_raw_parts(dacl.cast::<u8>(), size) }.to_vec())
    }

    /// Volume serial + 64-bit file index of an open file, for confirming a
    /// published destination still names the replacement this call wrote.
    /// FILETIME fields are two DWORDs each in the SDK layout.
    pub(super) fn handle_file_identity(file: &std::fs::File) -> Option<(u32, u32, u32)> {
        #[repr(C)]
        struct ByHandleFileInformation {
            file_attributes: u32,
            creation_time: [u32; 2],
            last_access_time: [u32; 2],
            last_write_time: [u32; 2],
            volume_serial_number: u32,
            file_size_high: u32,
            file_size_low: u32,
            number_of_links: u32,
            file_index_high: u32,
            file_index_low: u32,
        }
        unsafe extern "system" {
            fn GetFileInformationByHandle(
                handle: *mut c_void,
                information: *mut ByHandleFileInformation,
            ) -> i32;
        }
        let mut info = ByHandleFileInformation {
            file_attributes: 0,
            creation_time: [0; 2],
            last_access_time: [0; 2],
            last_write_time: [0; 2],
            volume_serial_number: 0,
            file_size_high: 0,
            file_size_low: 0,
            number_of_links: 0,
            file_index_high: 0,
            file_index_low: 0,
        };
        // SAFETY: the handle is live for the call and `info` outlives it.
        if unsafe { GetFileInformationByHandle(file.as_raw_handle().cast::<c_void>(), &mut info) }
            == 0
        {
            return None;
        }
        Some((
            info.volume_serial_number,
            info.file_index_high,
            info.file_index_low,
        ))
    }

    /// Read `file`'s DACL through its handle. The returned descriptor must
    /// stay alive while the DACL pointer is used.
    fn read_handle_dacl(file: &std::fs::File) -> std::io::Result<(Descriptor, *mut c_void)> {
        let mut dacl: *mut c_void = ptr::null_mut();
        let mut descriptor: *mut c_void = ptr::null_mut();
        let status = unsafe {
            GetSecurityInfo(
                file.as_raw_handle().cast::<c_void>(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION,
                ptr::null_mut(),
                ptr::null_mut(),
                &mut dacl,
                ptr::null_mut(),
                &mut descriptor,
            )
        };
        if status != ERROR_SUCCESS {
            return Err(error(status));
        }
        Ok((Descriptor(descriptor), dacl))
    }

    /// Read `file`'s mandatory integrity label ACL through its handle.
    fn read_handle_label(file: &std::fs::File) -> std::io::Result<(Descriptor, *mut c_void)> {
        let mut descriptor: *mut c_void = ptr::null_mut();
        let status = unsafe {
            GetSecurityInfo(
                file.as_raw_handle().cast::<c_void>(),
                SE_FILE_OBJECT,
                LABEL_SECURITY_INFORMATION,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                &mut descriptor,
            )
        };
        if status != ERROR_SUCCESS {
            return Err(error(status));
        }
        let mut present: i32 = 0;
        let mut sacl: *mut c_void = ptr::null_mut();
        let mut defaulted: i32 = 0;
        if unsafe { GetSecurityDescriptorSacl(descriptor, &mut present, &mut sacl, &mut defaulted) }
            == 0
        {
            return Err(std::io::Error::last_os_error());
        }
        let label = if present != 0 && !sacl.is_null() {
            sacl
        } else {
            ptr::null_mut()
        };
        Ok((Descriptor(descriptor), label))
    }

    /// Prove `file`'s DACL and label can be read through this handle
    /// (READ_CONTROL only). Used before staging so a target whose policy
    /// cannot be supplied never moves into quarantine.
    pub(super) fn require_policy_readable(file: &std::fs::File) -> std::io::Result<()> {
        let _ = read_handle_dacl(file)?;
        let _ = read_handle_label(file)?;
        Ok(())
    }

    /// Copy the opened `source` file's DACL and mandatory label onto the
    /// file at `to`. The source side is bound to the handle the caller
    /// opened through the retained quarantine directory, so a swapped
    /// directory entry cannot substitute a different staged original
    /// between staging and the copy; the target is the exclusive temp
    /// this call created inside that same owner-only directory.
    pub(super) fn copy_dacl_from_handle(source: &std::fs::File, to: &Path) -> std::io::Result<()> {
        let (_dacl_descriptor, dacl) = read_handle_dacl(source)?;
        let (_label_descriptor, label) = read_handle_label(source)?;
        let label = (!label.is_null()).then_some(label);
        write_dacl(to, dacl.cast_const(), label)
    }

    #[cfg(test)]
    pub(super) fn copy_dacl(from: &Path, to: &Path) -> std::io::Result<()> {
        let (_descriptor, dacl) = read_dacl(from)?;
        // The mandatory integrity label travels with the DACL: copying
        // only the DACL would publish the replacement under the temp
        // file's default label. A label read failure fails closed here,
        // like a DACL failure.
        let (_label_descriptor, label) = read_label(from)?;
        let label = (!label.is_null()).then_some(label);
        write_dacl(to, dacl, label)
    }

    /// Refuse when `path` is owned by another principal. The replacement
    /// temp file keeps the agent's owner, so publishing it over a foreign
    /// file would silently change owner-relative access (the old owner's
    /// implicit rights, and any OWNER RIGHTS grant, would move to the
    /// agent). The Unix path preserves uid/gid instead.
    pub(super) fn require_path_agent_owner(path: &Path) -> std::io::Result<()> {
        let mut name = wide(path);
        let mut owner: Sid = ptr::null_mut();
        let mut descriptor: *mut c_void = ptr::null_mut();
        let status = unsafe {
            GetNamedSecurityInfoW(
                name.as_mut_ptr(),
                SE_FILE_OBJECT,
                OWNER_SECURITY_INFORMATION,
                &mut owner,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                &mut descriptor,
            )
        };
        if status != ERROR_SUCCESS {
            return Err(error(status));
        }
        let _descriptor = Descriptor(descriptor);
        let agent = process_owner()?;
        // SAFETY: both SIDs are live for the duration of the call.
        if unsafe { EqualSid(owner, agent.as_ptr()) } == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "file is owned by another principal",
            ));
        }
        Ok(())
    }

    /// Hand `path` to this process's primary group, for the
    /// different-owner overwrite test. Enables SeTakeOwnershipPrivilege
    /// on this process token, then hands `path` to a fabricated foreign
    /// SID. Test runners execute as administrators, as does this build
    /// machine; without the privilege the owner change itself is refused
    /// and the test fails at the fixture, visibly.
    #[cfg(test)]
    pub(super) fn set_foreign_owner_for_test(path: &Path) -> std::io::Result<()> {
        const TOKEN_ADJUST_PRIVILEGES: u32 = 0x20;
        const SE_PRIVILEGE_ENABLED: u32 = 0x2;
        // SDK layout: LUID is two 32-bit members (4-byte alignment), so
        // the first LUID_AND_ATTRIBUTES entry starts at offset 4.
        #[repr(C)]
        #[derive(Clone, Copy)]
        struct Luid {
            low: u32,
            high: i32,
        }
        #[repr(C)]
        #[derive(Clone, Copy)]
        struct LuidAndAttributes {
            luid: Luid,
            attributes: u32,
        }
        #[repr(C)]
        struct TokenPrivileges {
            count: u32,
            privileges: [LuidAndAttributes; 2],
        }
        let mut token: *mut c_void = ptr::null_mut();
        let opened = unsafe {
            OpenProcessToken(
                GetCurrentProcess(),
                TOKEN_QUERY | TOKEN_ADJUST_PRIVILEGES,
                &mut token,
            )
        };
        if opened == 0 {
            return Err(std::io::Error::last_os_error());
        }
        let token = Handle(token);
        let wide_text =
            |text: &str| -> Vec<u16> { text.encode_utf16().chain(std::iter::once(0)).collect() };
        // Assigning an arbitrary owner SID needs SeRestorePrivilege;
        // SeTakeOwnershipPrivilege alone still refuses with 1307.
        let mut entries = [LuidAndAttributes {
            luid: Luid { low: 0, high: 0 },
            attributes: SE_PRIVILEGE_ENABLED,
        }; 2];
        for (index, privilege_name) in ["SeTakeOwnershipPrivilege", "SeRestorePrivilege"]
            .iter()
            .enumerate()
        {
            let name = wide_text(privilege_name);
            let mut luid = Luid { low: 0, high: 0 };
            if unsafe {
                LookupPrivilegeValueW(
                    ptr::null(),
                    name.as_ptr(),
                    &mut luid as *mut Luid as *mut u64,
                )
            } == 0
            {
                return Err(std::io::Error::last_os_error());
            }
            entries[index].luid = luid;
        }
        let privileges = TokenPrivileges {
            count: 2,
            privileges: entries,
        };
        if unsafe {
            AdjustTokenPrivileges(
                token.0,
                0,
                &privileges as *const TokenPrivileges as *const c_void,
                std::mem::size_of::<TokenPrivileges>() as u32,
                ptr::null_mut(),
                ptr::null_mut(),
            )
        } == 0
        {
            return Err(std::io::Error::last_os_error());
        }
        // AdjustTokenPrivileges also returns success when the privilege is
        // not assigned to the token (ERROR_NOT_ALL_ASSIGNED = 1300); only
        // that outcome means this host cannot run the fixture.
        if std::io::Error::last_os_error().raw_os_error() == Some(1300) {
            return Err(std::io::Error::from_raw_os_error(1300));
        }
        let mut foreign: Sid = ptr::null_mut();
        let sid_text = wide_text("S-1-5-21-1111111111-2222222222-3333333333-1001");
        if unsafe { ConvertStringSidToSidW(sid_text.as_ptr(), &mut foreign) } == 0 {
            return Err(std::io::Error::last_os_error());
        }
        struct SidGuard(Sid);
        impl Drop for SidGuard {
            fn drop(&mut self) {
                unsafe { LocalFree(self.0) };
            }
        }
        let _foreign = SidGuard(foreign);
        let mut name = wide(path);
        let status = unsafe {
            SetNamedSecurityInfoW(
                name.as_mut_ptr(),
                SE_FILE_OBJECT,
                OWNER_SECURITY_INFORMATION,
                foreign,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
            )
        };
        if status != ERROR_SUCCESS {
            return Err(error(status));
        }
        Ok(())
    }

    /// Stamp `path` with the HIGH mandatory integrity label (test setup).
    #[cfg(test)]
    pub(super) fn set_high_label_for_test(path: &Path) -> std::io::Result<()> {
        // S-1-16-12288 (WinMandatoryLevelHighSid) as raw SID bytes:
        // revision 1, one sub-authority, authority 16, RID 12288. The
        // sub-authority count must be 1: a count of 2 makes the kernel
        // store an empty SACL instead of the label.
        let sid_storage: [u8; 12] = [1, 1, 0, 0, 0, 0, 0, 16, 0x00, 0x30, 0, 0];
        let size = sid_storage.len() as u32;
        // ACL { Revision, Sbz1, AclSize, AceCount, Sbz2 } holding one
        // SYSTEM_MANDATORY_LABEL_ACE { AceType, AceFlags, AceSize, Mask, Sid }.
        const ACL_REVISION: u8 = 2;
        const SYSTEM_MANDATORY_LABEL_ACE_TYPE: u8 = 0x11;
        const SYSTEM_MANDATORY_LABEL_NO_WRITE_UP: u32 = 0x1;
        let ace_size = 8 + size as usize;
        let acl_size = 8 + ace_size;
        let mut acl = vec![0u8; acl_size];
        acl[0] = ACL_REVISION;
        acl[2..4].copy_from_slice(&(acl_size as u16).to_le_bytes());
        acl[4..6].copy_from_slice(&1u16.to_le_bytes());
        acl[8] = SYSTEM_MANDATORY_LABEL_ACE_TYPE;
        acl[9] = 0;
        acl[10..12].copy_from_slice(&(ace_size as u16).to_le_bytes());
        acl[12..16].copy_from_slice(&SYSTEM_MANDATORY_LABEL_NO_WRITE_UP.to_le_bytes());
        acl[16..16 + size as usize].copy_from_slice(unsafe {
            std::slice::from_raw_parts(sid_storage.as_ptr().cast::<u8>(), size as usize)
        });
        let ace = acl;
        let mut name = wide(path);
        let status = unsafe {
            SetNamedSecurityInfoW(
                name.as_mut_ptr(),
                SE_FILE_OBJECT,
                LABEL_SECURITY_INFORMATION,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null(),
                ace.as_ptr().cast::<c_void>(),
            )
        };
        if status != ERROR_SUCCESS {
            return Err(error(status));
        }
        Ok(())
    }

    /// The integrity level RID of `path`'s mandatory label, if it has one.
    #[cfg(test)]
    pub(super) fn mandatory_label_rid(path: &Path) -> Option<u32> {
        let (_descriptor, label) = read_label(path).ok()?;
        if label.is_null() {
            return None;
        }
        // SAFETY: label is an ACL whose first ACE is the mandatory label;
        // its Sid starts after the 8-byte ACL header and the 8-byte ACE
        // header. The last sub-authority is the integrity RID.
        let sid = unsafe { label.cast::<u8>().add(16) };
        let count = unsafe { *sid.add(1) } as usize;
        if count == 0 {
            return None;
        }
        let rid_at = 8 + 4 * (count - 1);
        let rid = unsafe { (sid.add(rid_at) as *const u32).read_unaligned() };
        Some(rid)
    }

    #[cfg(test)]
    pub(super) fn dacl_is_protected(path: &Path) -> std::io::Result<bool> {
        let (descriptor, _dacl) = read_dacl(path)?;
        // `SECURITY_DESCRIPTOR.Control` is the `u16` at offset 2.
        let control = unsafe {
            descriptor
                .0
                .cast::<u8>()
                .add(2)
                .cast::<u16>()
                .read_unaligned()
        };
        Ok(control & SE_DACL_PROTECTED != 0)
    }
}

/// Link `from` at `to` without replacing an existing entry. The two names may
/// live in different verified directory handles.
fn link_no_replace(from_dir: &Dir, from: &Path, to_dir: &Dir, to: &Path) -> std::io::Result<()> {
    #[cfg(test)]
    let injected = FAIL_HARD_LINK.with(|flag| flag.replace(false));
    #[cfg(not(test))]
    let injected = false;
    if injected {
        return Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "injected hard-link failure",
        ));
    }
    #[cfg(test)]
    if FAIL_HARD_LINK_TRANSIENT.with(|flag| flag.replace(false)) {
        return Err(std::io::Error::other(
            "injected transient hard-link failure",
        ));
    }
    #[cfg(test)]
    if FAIL_HARD_LINK_PERMISSION.with(|flag| flag.replace(false)) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "injected permission failure",
        ));
    }
    from_dir.hard_link(from, to_dir, to)
}

/// Resolve the destination parent directory handle and file name for a
/// publication. The same handle is retained for the link and the flush,
/// so a parent renamed between the two cannot redirect either operation
/// to a different directory that took its pathname.
fn open_destination_parent(to_dir: &Dir, to: &Path) -> std::io::Result<(Dir, PathBuf)> {
    let parent = to
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let file_name = to.file_name().ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "destination has no file name",
        )
    })?;
    Ok((to_dir.open_dir(parent)?, PathBuf::from(file_name)))
}

/// Make the published name durable before the source link is removed. A crash
/// after this returns cannot lose the name the caller was told exists, and a
/// failed sync keeps the source link and recovery record available.
fn finish_publication(
    from_dir: &Dir,
    from: &Path,
    parent_dir: &Dir,
    file_name: &Path,
    remove_source: bool,
) -> std::io::Result<()> {
    #[cfg(test)]
    if FAIL_PUBLISH_SYNC.swap(false, Ordering::SeqCst) {
        return Err(std::io::Error::other("injected publication sync failure"));
    }
    sync_parent_entry(parent_dir, file_name)?;
    // The destination is live once the link exists. A failed cleanup of the
    // source temp must not be reported as a publication failure. Restore
    // keeps the source name until the reported path is confirmed, so its
    // caller passes remove_source=false and cleans up itself.
    if remove_source {
        #[cfg(test)]
        let cleanup = if FAIL_PUBLISH_CLEANUP.swap(false, Ordering::SeqCst) {
            Err(std::io::Error::other("injected publish cleanup failure"))
        } else {
            from_dir.remove_file(from)
        };
        #[cfg(not(test))]
        let cleanup = from_dir.remove_file(from);
        let _ = cleanup;
    }
    Ok(())
}

/// True when `relative` under `dest_dir` names the same file as `staged`
/// under `staged_dir`. Both sides resolve through their retained directory
/// handles, never the process working directory. Used to tell a restore
/// retry's own earlier link apart from another writer's occupant: only the
/// former may skip relinking and retry just the directory sync.
#[allow(unsafe_code)]
fn destination_names_staged(
    dest_dir: &Dir,
    relative: &Path,
    staged_dir: &Dir,
    staged: &Path,
) -> bool {
    #[cfg(unix)]
    {
        use cap_std::fs::MetadataExt as _;
        let identity = |dir: &Dir, name: &Path| {
            dir.symlink_metadata(name)
                .ok()
                .map(|metadata| (metadata.dev(), metadata.ino()))
        };
        identity(dest_dir, relative).is_some()
            && identity(dest_dir, relative) == identity(staged_dir, staged)
    }
    #[cfg(windows)]
    {
        // A symbolic-link occupant opens onto its target's identity, so it
        // would look like our own link; refuse it before opening anything.
        if dest_dir
            .symlink_metadata(relative)
            .is_ok_and(|metadata| metadata.file_type().is_symlink())
        {
            return false;
        }
        // `MetadataExt::file_index` is unstable, so read the volume serial
        // and 64-bit file index through a handle instead. FILETIME is two
        // DWORDs in the SDK layout; u64 fields would shift every later
        // field and compare the wrong words.
        #[repr(C)]
        struct ByHandleFileInformation {
            file_attributes: u32,
            creation_time: [u32; 2],
            last_access_time: [u32; 2],
            last_write_time: [u32; 2],
            volume_serial_number: u32,
            file_size_high: u32,
            file_size_low: u32,
            number_of_links: u32,
            file_index_high: u32,
            file_index_low: u32,
        }
        unsafe extern "system" {
            fn GetFileInformationByHandle(
                handle: *mut std::ffi::c_void,
                information: *mut ByHandleFileInformation,
            ) -> i32;
        }
        fn identity(dir: &Dir, name: &Path) -> Option<(u32, u32, u32)> {
            use std::os::windows::io::AsRawHandle as _;
            let file = dir.open(name).ok()?.into_std();
            let mut info = ByHandleFileInformation {
                file_attributes: 0,
                creation_time: [0; 2],
                last_access_time: [0; 2],
                last_write_time: [0; 2],
                volume_serial_number: 0,
                file_size_high: 0,
                file_size_low: 0,
                number_of_links: 0,
                file_index_high: 0,
                file_index_low: 0,
            };
            // SAFETY: the handle is live for the call and `info` outlives it.
            if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
                return None;
            }
            Some((
                info.volume_serial_number,
                info.file_index_high,
                info.file_index_low,
            ))
        }
        identity(dest_dir, relative).is_some()
            && identity(dest_dir, relative) == identity(staged_dir, staged)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (dest_dir, relative, staged_dir, staged);
        false
    }
}

/// True when `path` still names the file with `identity`. A parent moved
/// during publication keeps the file's identity but not its pathname.
fn path_names_identity(path: &Path, identity: Option<(u64, u64)>) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        match identity {
            // symlink_metadata never follows the final component: a link
            // to the staged file reports the link's own identity and is
            // not a regular file, so it cannot pass as the published name.
            Some(identity) => std::fs::symlink_metadata(path).is_ok_and(|metadata| {
                metadata.file_type().is_file() && (metadata.dev(), metadata.ino()) == identity
            }),
            None => false,
        }
    }
    #[cfg(windows)]
    {
        let _ = identity;
        // No stable identity is exposed here, but a symlink occupant must
        // still never confirm: refuse reparse-point final components and
        // require a regular file entry to exist.
        std::fs::symlink_metadata(path)
            .is_ok_and(|metadata| metadata.is_file() && !metadata.file_type().is_symlink())
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (path, identity);
        true
    }
}

/// Outcome of a publication attempt. `NotDurable` means this call linked or
/// moved the file and the flush failed, so the name is visible but its
/// durability is unproven. A refused link or rename returns `Err`, so a caller
/// cannot attribute an occupant's bytes to this call.
#[derive(Debug)]
enum Publish {
    Durable,
    NotDurable(std::io::Error),
}

/// Restore can rename in one step when the volume has no hard links.
///
/// The rename fallback is the only path without an atomic no-replace
/// guarantee: a writer that publishes between the occupancy check and the
/// rename can be displaced. Only a volume that cannot hard-link selects it, so
/// an unrelated link failure keeps the staged bytes instead of losing the
/// no-replace guarantee.
fn publish_no_replace(
    from_dir: &Dir,
    from: &Path,
    to_dir: &Dir,
    to: &Path,
    keep_source: bool,
) -> std::io::Result<Publish> {
    #[cfg(test)]
    if FAIL_RESTORE_PUBLISH.swap(false, Ordering::SeqCst) {
        // Simulate a writer that publishes after the caller's pre-check, then
        // let the real publisher refuse the now occupied destination.
        to_dir
            .write(to, b"other writer")
            .expect("test hook publishes a sentinel");
    }
    let (parent_dir, file_name) = open_destination_parent(to_dir, to)?;
    match link_no_replace(from_dir, from, &parent_dir, &file_name) {
        Ok(()) => match finish_publication(from_dir, from, &parent_dir, &file_name, !keep_source) {
            Ok(()) => Ok(Publish::Durable),
            Err(cause) => Ok(Publish::NotDurable(cause)),
        },
        Err(cause) if cause.kind() == std::io::ErrorKind::Unsupported => {
            rename_fallback(from_dir, from, &parent_dir, &file_name)
        }
        // Any other link failure, including a permission denial that a
        // link-capable volume or a host policy can produce, is ambiguous. The
        // staged file and its recovery record stay, so a retry or a manual
        // restore keeps the bytes.
        Err(cause) => Err(cause),
    }
}

/// Move a staged file to its original name without replacing an occupant.
/// A successful rename is flushed before the caller can drop the recovery
/// record, so a crash cannot keep the record removal and lose the rename.
fn rename_fallback(
    from_dir: &Dir,
    from: &Path,
    to_dir: &Dir,
    to: &Path,
) -> std::io::Result<Publish> {
    // ponytail: occupancy check then rename is racy against an unrelated
    // writer. It runs only when the volume cannot hard-link; a filesystem with
    // an atomic no-replace rename primitive would remove the race.
    #[cfg(test)]
    HARD_LINK_FALLBACK_USED.with(|flag| flag.set(true));
    stage_original(from_dir, from, to_dir, to)?;
    #[cfg(test)]
    if FAIL_RESTORE_SYNC.swap(false, Ordering::SeqCst) {
        return Ok(Publish::NotDurable(std::io::Error::other(
            "injected restore sync failure",
        )));
    }
    match sync_parent_entry(to_dir, to) {
        Ok(()) => Ok(Publish::Durable),
        Err(cause) => Ok(Publish::NotDurable(cause)),
    }
}

/// Probe the volume's hard-link support inside the verified quarantine
/// directory. Only an explicit "operation unsupported" answer proves that the
/// volume lacks the link operation. Linux exFAT reports `PermissionDenied`, but
/// a host policy can deny links on a link-capable volume with the same error,
/// so a denial stays ambiguous and the caller keeps the staged file instead of
/// publishing it through the non-atomic rename fallback.
fn hard_link_supported(quarantine: &Dir) -> std::io::Result<bool> {
    let id = new_id();
    let first = PathBuf::from(format!("{id}.probe-a"));
    let second = PathBuf::from(format!("{id}.probe-b"));
    let file = create_new_file(quarantine, &first)?;
    drop(file);
    let supported = match quarantine.hard_link(&first, quarantine, &second) {
        Ok(()) => {
            let _ = quarantine.remove_file(&second);
            true
        }
        Err(cause) if cause.kind() == std::io::ErrorKind::Unsupported => false,
        Err(cause) => {
            let _ = quarantine.remove_file(&first);
            return Err(cause);
        }
    };
    let _ = quarantine.remove_file(&first);
    Ok(supported)
}

/// Prove that the actual file can be linked back after staging. A Linux
/// `protected_hardlinks` policy denies a link to a file the agent does not own,
/// and the staged inode keeps its owner. The volume probe uses a file the agent
/// created, so it cannot see that per-file denial. The probe link is created in
/// the file's own parent, which is also the directory restore links into, so a
/// denied add right there refuses the operation too. The probe stays inside
/// that parent: a root-level link would expose the inode to every account that
/// can read the write root, even when the file's own directory is private.
/// Reject the operation before the original moves instead of leaving bytes that
/// restore cannot return. An unsupported link operation stays allowed because
/// restore has the rename fallback for that case.
fn restore_supported(root: &Dir, from: &Path) -> std::io::Result<()> {
    #[cfg(test)]
    if FAIL_RESTORE_PROBE.swap(false, Ordering::SeqCst) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "injected restore probe failure",
        ));
    }
    let parent = from
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let name = from.file_name().ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "restore probe needs a file name",
        )
    })?;
    let parent_dir = root.open_dir(parent)?;
    let probe = PathBuf::from(format!("{}.restore-probe", new_id()));
    match parent_dir.hard_link(name, &parent_dir, &probe) {
        Ok(()) => parent_dir.remove_file(&probe).map_err(|cause| {
            // An untracked link would keep the document bytes reachable after
            // the restored file is deleted, so the original must not move.
            std::io::Error::new(
                cause.kind(),
                format!(
                    "cannot remove the restore probe {}: {cause}",
                    probe.display()
                ),
            )
        }),
        Err(cause) if cause.kind() == std::io::ErrorKind::Unsupported => Ok(()),
        Err(cause) => Err(cause),
    }
}

/// Check the write root before a confirmation is spent. Overwrite keeps this
/// early refusal for volumes without hard links. Restore can use a fallback on
/// those volumes: it checks the destination, then moves the staged file in one
/// rename without leaving an empty reservation behind.
/// `Ok(false)` means the volume genuinely lacks hard links. Every other
/// failure is a pre-stage problem, such as a file occupying the quarantine
/// path, and must not be reported as an unsupported volume.
fn no_replace_supported(quarantine: &Dir) -> Result<bool, Value> {
    hard_link_supported(quarantine)
        .map_err(|cause| pre_consume_failed(format!("cannot probe hard-link support: {cause}")))
}

/// Move an original straight to its final quarantine name without reserving
/// an empty file there. The recovery id is exclusive to this call, so an
/// interruption leaves either the original in place or the full bytes staged;
/// a sidecar can never publish an empty placeholder as the original.
fn stage_original(from_dir: &Dir, from: &Path, to_dir: &Dir, to: &Path) -> std::io::Result<()> {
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
fn create_recovery_record(
    quarantine: &Dir,
    original: &str,
    operation: &str,
    mut next_id: impl FnMut() -> String,
) -> Result<(String, PathBuf, PathBuf), Value> {
    for _ in 0..MAX_RECORD_ATTEMPTS {
        let id = next_id();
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
static NEXT_ID: AtomicU64 = AtomicU64::new(0);

/// OS randomness for id/token entropy. Confirmation tokens are minted
/// from new_id, so pid+clock+sequence alone would be guessable by a
/// caller who knows the process and approximate time; mix in 64 bits
/// from the system RNG instead. Zero when the OS source is unavailable
/// (the remaining components still keep ids distinct).
#[cfg(unix)]
fn os_random_u64() -> u64 {
    use std::io::Read as _;
    let mut buf = [0u8; 8];
    match std::fs::File::open("/dev/urandom") {
        Ok(mut file) => {
            if file.read_exact(&mut buf).is_ok() {
                return u64::from_le_bytes(buf);
            }
        }
        Err(_) => {}
    }
    0
}

#[cfg(windows)]
#[allow(unsafe_code)]
fn os_random_u64() -> u64 {
    unsafe extern "system" {
        fn SystemFunction036(buffer: *mut u8, length: u32) -> i32;
    }
    let mut buf = [0u8; 8];
    // SAFETY: SystemFunction036 fills exactly `length` bytes at `buffer`.
    if unsafe { SystemFunction036(buf.as_mut_ptr(), buf.len() as u32) } != 0 {
        return u64::from_le_bytes(buf);
    }
    0
}

#[cfg(not(any(unix, windows)))]
fn os_random_u64() -> u64 {
    0
}

fn new_id() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let sequence = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    format!(
        "{:x}-{:x}-{:x}-{:x}",
        std::process::id(),
        nanos,
        sequence,
        os_random_u64()
    )
}

fn now_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

/// Ids become file names under quarantine, so reject separators and parent
/// references from both tokens and recovery metadata read back from disk.
fn valid_component(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 96
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

const TOKEN_PREFIX: &str = "token-";

/// Bare file name of a token record inside the token directory. Keeping it
/// relative makes every later operation a Dir-relative call on the root handle.
fn token_name(token: &str) -> Option<String> {
    if !valid_component(token) {
        return None;
    }
    Some(format!("{TOKEN_PREFIX}{token}.json"))
}

/// Rebuild an entry from the metadata left under a configured write root.
/// Invalid or stale metadata is skipped, never trusted as a recovery target.
fn load_entry(entry_id: &str, roots: &[PathBuf]) -> Result<Entry, Value> {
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
            || original.starts_with(root.join(QUARANTINE_DIR))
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

fn stage(path: &Path, operation: &str, roots: &[PathBuf]) -> Result<String, Value> {
    stage_with_id(path, operation, roots, new_id)
}

fn stage_with_id(
    path: &Path,
    operation: &str,
    roots: &[PathBuf],
    next_id: impl FnMut() -> String,
) -> Result<String, Value> {
    let (dir, root, relative) = root_dir_for(path, roots)?;
    let quarantine = Path::new(QUARANTINE_DIR);
    let Some(original) = lossless_path_text(path) else {
        return Err(error(
            "invalid_input",
            "path does not have a lossless text form".to_owned(),
        ));
    };
    // ponytail: a whole directory must never be swept into quarantine by a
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
    if let Err(cause) = sync_directory(&root) {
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
        create_recovery_record(&quarantine_dir, original, operation, next_id)?;
    // The sidecar must be durable before the caller returns its id. Sync the
    // entry here because `root` is the only absolute path in scope; see
    // `sync_directory` for why the capability handle cannot do it.
    #[cfg(unix)]
    if let Err(cause) = sync_directory(&root.join(quarantine)) {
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
    // The rename changes both directories. Resolve them before `entry` takes
    // `root`, so a post-move sync failure can still name both.
    let source_parent = root.join(relative.parent().unwrap_or_else(|| Path::new("")));
    let staged_directory = root.join(quarantine);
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
    // Register the entry before the durability step, so an id reported after a
    // sync failure still resolves through restore_quarantine.
    entries()
        .lock()
        .map_err(|_| error("internal", "recovery index lock was poisoned".to_owned()))?
        .insert(id.clone(), entry);
    // The rename changed both directories: the source lost an entry and
    // quarantine gained one. Sync both before the id leaves this process. A
    // failure is post-move, so the response still carries the id to restore.
    if let Err(cause) = sync_staged_directories(&source_parent, &staged_directory) {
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

fn replay() -> Value {
    error(
        "confirmation_replay",
        "the confirmation token is unknown or already used".to_owned(),
    )
}

/// Open the token directory from an authorized root handle. A symlink or a
/// non-directory at TOKEN_DIR is refused instead of followed, and the write
/// root is verified before the directory is created.
fn token_dir_handle(root: &Path, create: bool) -> Result<Dir, Value> {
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
fn open_entry_nofollow(dir: &Dir, name: &Path) -> std::io::Result<cap_std::fs::File> {
    use cap_std::fs::OpenOptionsExt;
    let mut options = OpenOptions::new();
    options
        .read(true)
        .custom_flags(crate::unix_policy::NO_FOLLOW | crate::unix_policy::NONBLOCK);
    dir.open_with(name, &options)
}

#[cfg(windows)]
fn open_entry_nofollow(dir: &Dir, name: &Path) -> std::io::Result<cap_std::fs::File> {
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
fn open_entry_nofollow(_dir: &Dir, _name: &Path) -> std::io::Result<cap_std::fs::File> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "cannot open a record without following symlinks on this platform",
    ))
}

/// True when an opened entry belongs to the account running the agent.
#[cfg(unix)]
fn entry_owner_matches(dir: &Dir, entry: &std::fs::File) -> std::io::Result<bool> {
    use std::os::unix::fs::MetadataExt;
    let _ = dir;
    Ok(entry.metadata()?.uid() == crate::unix_policy::effective_uid())
}

#[cfg(windows)]
fn entry_owner_matches(dir: &Dir, entry: &std::fs::File) -> std::io::Result<bool> {
    let dir_handle = dir.try_clone()?.into_std_file();
    replacement_dacl::same_owner(entry, &dir_handle)
}

#[cfg(not(any(unix, windows)))]
fn entry_owner_matches(_dir: &Dir, _entry: &std::fs::File) -> std::io::Result<bool> {
    Ok(false)
}

/// Largest supported token/recovery record. Legitimate records are a few
/// hundred bytes; the bound is on the read itself so a file that grows
/// after its metadata check still cannot exhaust memory.
const MAX_RECORD_BYTES: u64 = 64 * 1024;

/// Read a record through the directory handle, rejecting symlinks, non-regular
/// entries, and entries another principal left behind.
fn read_regular_file(dir: &Dir, name: &Path) -> Result<String, std::io::Error> {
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

fn cleanup_expired_tokens(dir: &Dir) {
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
static FAIL_TOKEN_WRITE: AtomicBool = AtomicBool::new(false);

#[cfg(test)]
fn write_token_record(handle: &mut cap_std::fs::File, bytes: &[u8]) -> std::io::Result<()> {
    if FAIL_TOKEN_WRITE.swap(false, Ordering::SeqCst) {
        return Err(std::io::Error::other("injected token write failure"));
    }
    handle.write_all(bytes)
}

#[cfg(not(test))]
fn write_token_record(handle: &mut cap_std::fs::File, bytes: &[u8]) -> std::io::Result<()> {
    handle.write_all(bytes)
}

fn store_token(root: &Path, token: &str, operation: &str, path: &Path) -> Result<(), Value> {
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
fn consume(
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

/// Open a source without waiting for a writer. On Unix a pipe swapped in
/// after validation would otherwise block `open` until a writer appears.
fn open_source_nonblocking(dir: &Dir, relative: &Path) -> std::io::Result<cap_std::fs::File> {
    let mut options = OpenOptions::new();
    options.read(true);
    // ponytail: cap-std hides `nonblock` behind its cap-fs-ext shim. The
    // inherent setter avoids adding a dependency for one flag.
    options._cap_fs_ext_nonblock(true);
    dir.open_with(relative, &options)
}

/// Open a validated source through a retained root handle. A symlink swapped
/// in after validation is rejected instead of being followed outside the read
/// root. The caller streams from this handle, so a large source is never held
/// in memory as a whole.
fn read_authorized_source(dir: &Dir, relative: &Path) -> Result<cap_std::fs::File, Value> {
    let kind = dir
        .symlink_metadata(relative)
        .map_err(|cause| error("invalid_input", format!("cannot read source: {cause}")))?;
    if !kind.file_type().is_file() {
        return Err(error(
            "invalid_input",
            "source is not a regular file".to_owned(),
        ));
    }
    let file = open_source_nonblocking(dir, relative)
        .map_err(|cause| error("invalid_input", format!("cannot read source: {cause}")))?;
    let opened = file
        .metadata()
        .map_err(|cause| error("invalid_input", format!("cannot read source: {cause}")))?;
    if !opened.file_type().is_file() {
        return Err(error(
            "invalid_input",
            "source is not a regular file".to_owned(),
        ));
    }
    Ok(file)
}

/// Stream a validated source into the reserved temporary file. The test
/// injection stops after one chunk so cleanup can be checked deterministically.
#[cfg(test)]
fn copy_source(
    source: &mut cap_std::fs::File,
    temp: &mut cap_std::fs::File,
) -> std::io::Result<()> {
    if FAIL_SOURCE_COPY.swap(false, Ordering::SeqCst) {
        let mut chunk = [0u8; 8];
        let count = source.read(&mut chunk)?;
        temp.write_all(&chunk[..count])?;
        return Err(std::io::Error::other("injected source copy failure"));
    }
    std::io::copy(source, temp).map(|_| ())
}

#[cfg(not(test))]
fn copy_source(
    source: &mut cap_std::fs::File,
    temp: &mut cap_std::fs::File,
) -> std::io::Result<()> {
    std::io::copy(source, temp).map(|_| ())
}

pub fn execute(
    tool: &str,
    fields: &serde_json::Map<String, Value>,
    allowed: bool,
    read_roots: &[PathBuf],
    write_roots: &[PathBuf],
) -> Value {
    if !allowed {
        return error(
            "destructive_not_allowed",
            format!("{tool} requires --allow-destructive"),
        );
    }
    match tool {
        "prepare_destructive" => {
            let Some(operation) = fields.get("operation").and_then(Value::as_str) else {
                return error("invalid_input", "operation is required".to_owned());
            };
            if !matches!(operation, "delete_file" | "overwrite_file") {
                return error(
                    "invalid_input",
                    format!("unsupported operation: {operation}"),
                );
            }
            let Some(path) = fields.get("path").and_then(Value::as_str) else {
                return error("invalid_input", "path is required".to_owned());
            };
            let canonical = match canonical_in(path, write_roots) {
                Ok(path) => path,
                Err(value) => return value,
            };
            // A confirmation must never authorize a quarantined recovery file.
            if let Err(value) = root_dir_for(&canonical, write_roots) {
                return value;
            }
            let token = new_id();
            let root = match write_root_for(&canonical, write_roots) {
                Ok(root) => root,
                Err(value) => return value,
            };
            if let Err(value) = store_token(&root, &token, operation, &canonical) {
                return value;
            }
            ok(
                tool,
                json!({
                    "operation": operation,
                    "path": canonical.to_string_lossy(),
                    "confirmation_token": token,
                }),
            )
        }
        "delete_file" => {
            let Some(path) = fields.get("path").and_then(Value::as_str) else {
                return error("invalid_input", "path is required".to_owned());
            };
            let Some(token) = fields.get("confirmation_token").and_then(Value::as_str) else {
                return error(
                    "confirmation_required",
                    "confirmation_token is required".to_owned(),
                );
            };
            let canonical = match canonical_in(path, write_roots) {
                Ok(path) => path,
                Err(value) => return value,
            };
            if let Err(value) = consume(token, "delete_file", &canonical, write_roots) {
                return value;
            }
            match stage(&canonical, "delete_file", write_roots) {
                Ok(entry_id) => ok(
                    tool,
                    json!({"deleted": true, "committed": true, "entry_id": entry_id}),
                ),
                Err(value) => value,
            }
        }
        "overwrite_file" => {
            let Some(source) = fields.get("source").and_then(Value::as_str) else {
                return error("invalid_input", "source is required".to_owned());
            };
            let Some(path) = fields.get("path").and_then(Value::as_str) else {
                return error("invalid_input", "path is required".to_owned());
            };
            let Some(token) = fields.get("confirmation_token").and_then(Value::as_str) else {
                return error(
                    "confirmation_required",
                    "confirmation_token is required".to_owned(),
                );
            };
            let source = match canonical_in(source, read_roots) {
                Ok(path) => path,
                Err(value) => return value,
            };
            let target = match canonical_in(path, write_roots) {
                Ok(path) => path,
                Err(value) => return value,
            };
            let (write_dir, _, _) = match root_dir_for(&target, write_roots) {
                Ok(parts) => parts,
                Err(value) => return value,
            };
            let Ok(write_root) = write_root_for(&target, write_roots) else {
                return error("internal", "write root changed during overwrite".to_owned());
            };
            // Prepare and verify the quarantine directory before the token is
            // spent. The probe and every later temp operation use this handle.
            let quarantine_dir = match quarantine_handle(&write_dir, &write_root, true) {
                Ok(dir) => dir,
                Err(cause) => {
                    return pre_consume_failed(format!(
                        "cannot prepare the staging directory: {cause}"
                    ));
                }
            };
            match no_replace_supported(&quarantine_dir) {
                Ok(true) => {}
                Ok(false) => {
                    let mut response = error(
                        "unsupported_volume",
                        "overwrite_file needs hard-link publication; the write volume does not support it"
                            .to_owned(),
                    );
                    if let Some(object) = response.get_mut("error").and_then(Value::as_object_mut) {
                        object.insert(
                            "next_action".to_owned(),
                            Value::from(
                                "The confirmation token was not consumed. Retry with the same unexpired token if this write volume supports hard-link publication.",
                            ),
                        );
                    }
                    return response;
                }
                Err(value) => return value,
            }
            let (source_dir, _, source_relative) = match root_dir_for(&source, read_roots) {
                Ok(parts) => parts,
                Err(value) => return value,
            };
            let mut source_file = match read_authorized_source(&source_dir, &source_relative) {
                Ok(file) => file,
                Err(value) => return value,
            };
            if let Err(value) = consume(token, "overwrite_file", &target, write_roots) {
                return value;
            }
            let (dir, _, relative) = match root_dir_for(&target, write_roots) {
                Ok(parts) => parts,
                Err(value) => return value,
            };
            // Refuse an unreadable target before staging it. The publication
            // policy is read again from the staged file, but a target that
            // cannot supply its policy at all must not move.
            #[cfg(unix)]
            if let Err(cause) = read_replacement_policy(&dir, &relative) {
                return error(
                    "write_failed",
                    format!("cannot read target permissions: {cause}"),
                );
            }
            // The replacement temp keeps the agent's owner. Publishing it
            // over a file owned by another principal would silently change
            // owner-relative access, so refuse before staging while the
            // target is still in place.
            #[cfg(windows)]
            if let Err(cause) = replacement_dacl::require_path_agent_owner(&target) {
                let message = if cause.kind() == std::io::ErrorKind::PermissionDenied {
                    format!("cannot overwrite a file owned by another principal: {cause}")
                } else {
                    format!("cannot read target owner: {cause}")
                };
                return error("write_failed", message);
            }
            // The owner check needs only READ_CONTROL; a target denying
            // FILE_READ_DATA would pass it, move into quarantine, and then
            // fail the staged policy read. Prove the policy is readable
            // before staging so such a target never moves.
            #[cfg(windows)]
            if let Err(cause) = open_for_dacl(&target)
                .and_then(|probe| replacement_dacl::require_policy_readable(&probe))
            {
                return error(
                    "write_failed",
                    format!("cannot read target permissions: {cause}"),
                );
            }
            // Fill an exclusive, owner-only temporary file before staging the
            // original. A failed copy removes only that file, so the target
            // stays in place. The temp lives in the verified quarantine handle,
            // so every later operation uses the directory that passed the
            // privacy check instead of resolving the name again.
            let temp = PathBuf::from(format!("{}.tmp", new_id()));
            let mut temp_file = match create_replacement_file(&quarantine_dir, &temp) {
                Ok(file) => file,
                Err(write_error) => {
                    return error(
                        "write_failed",
                        format!("cannot write target: {write_error}"),
                    );
                }
            };
            if let Err(cause) = copy_source(&mut source_file, &mut temp_file) {
                drop(temp_file);
                let _ = quarantine_dir.remove_file(&temp);
                return error(
                    "copy_failed",
                    format!("cannot copy source to target: {cause}"),
                );
            }
            drop(source_file);
            // The link publishes `temp`, so its contents must be on disk
            // first; a directory flush alone would not make them durable.
            if let Err(cause) = temp_file.sync_all() {
                drop(temp_file);
                let _ = quarantine_dir.remove_file(&temp);
                return error(
                    "write_failed",
                    format!("cannot flush the replacement contents: {cause}"),
                );
            }
            let entry_id = match stage(&target, "overwrite_file", write_roots) {
                Ok(id) => id,
                Err(value) => {
                    drop(temp_file);
                    let _ = quarantine_dir.remove_file(&temp);
                    return value;
                }
            };
            // The policy must come from the file that staging actually moved.
            // Another writer can replace the target after validation, so values
            // read before the rename can describe a different file. Apply the
            // staged policy and fail closed if it cannot be read or applied;
            // the original then stays recoverable by id.
            #[cfg(windows)]
            {
                // Bind the policy source to the staged original opened
                // through the retained quarantine handle, so a swapped
                // entry cannot substitute a different displaced file. The
                // target is the exclusive temp this call created in that
                // same owner-only directory.
                let staged_name = PathBuf::from(format!("{entry_id}.bin"));
                // READ_CONTROL only: the policy read must not need
                // FILE_READ_DATA on the staged original.
                let mut staged_options = OpenOptions::new();
                {
                    use cap_std::fs::OpenOptionsExt as _;
                    staged_options.access_mode(0x0002_0000);
                }
                let applied = quarantine_dir
                    .open_with(&staged_name, &staged_options)
                    .and_then(|staged_file| {
                        let staged_std = staged_file.into_std();
                        use std::os::windows::fs::MetadataExt as _;
                        if staged_std.metadata()?.file_attributes() & 0x400 != 0 {
                            return Err(std::io::Error::new(
                                std::io::ErrorKind::InvalidData,
                                "staged original is a reparse point",
                            ));
                        }
                        let temp_path = write_root.join(QUARANTINE_DIR).join(&temp);
                        replacement_dacl::copy_dacl_from_handle(&staged_std, &temp_path)
                    });
                if let Err(cause) = applied {
                    drop(temp_file);
                    let _ = quarantine_dir.remove_file(&temp);
                    let response = error(
                        "write_failed",
                        format!("cannot preserve target permissions: {cause}"),
                    );
                    return post_stage_failed(response, &entry_id, &write_root);
                }
            }
            #[cfg(unix)]
            {
                let staged = PathBuf::from(format!("{entry_id}.bin"));
                let applied = read_replacement_policy(&quarantine_dir, &staged).and_then(
                    |(mode, uid, gid, acl)| {
                        preserve_replacement_policy(&temp_file, mode, uid, gid, acl.as_ref())
                    },
                );
                if let Err(cause) = applied {
                    drop(temp_file);
                    let _ = quarantine_dir.remove_file(&temp);
                    let response = error(
                        "write_failed",
                        format!("cannot preserve target permissions: {cause}"),
                    );
                    return post_stage_failed(response, &entry_id, &write_root);
                }
                if let Err(cause) = temp_file.sync_all() {
                    drop(temp_file);
                    let _ = quarantine_dir.remove_file(&temp);
                    let response = error(
                        "write_failed",
                        format!("cannot flush the replacement metadata: {cause}"),
                    );
                    return post_stage_failed(response, &entry_id, &write_root);
                }
            }
            #[cfg(windows)]
            let overwrite_identity = temp_file
                .try_clone()
                .ok()
                .and_then(|cloned| replacement_dacl::handle_file_identity(&cloned.into_std()));
            drop(temp_file);
            // Retain the destination parent handle for both the link and
            // the flush, so a parent renamed in between cannot redirect
            // either operation to a different directory.
            let (parent_dir, file_name) = match open_destination_parent(&dir, &relative) {
                Ok(parts) => parts,
                Err(cause) => {
                    let _ = quarantine_dir.remove_file(&temp);
                    let response = error(
                        "write_failed",
                        format!("cannot open destination directory: {cause}"),
                    );
                    return post_stage_failed(response, &entry_id, &write_root);
                }
            };
            #[cfg(unix)]
            let published_identity = {
                use cap_std::fs::MetadataExt as _;
                quarantine_dir
                    .symlink_metadata(&temp)
                    .ok()
                    .map(|metadata| (metadata.dev(), metadata.ino()))
            };
            if let Err(write_error) =
                link_no_replace(&quarantine_dir, &temp, &parent_dir, &file_name)
            {
                let _ = quarantine_dir.remove_file(&temp);
                return write_failed(&write_error, recover(&entry_id, write_roots), &entry_id);
            }
            // The link is the publication. Only a failed link rolls back; a
            // failed directory sync leaves the replacement visible, so the
            // caller must not be told the write never happened.
            if let Err(cause) =
                finish_publication(&quarantine_dir, &temp, &parent_dir, &file_name, true)
            {
                let _ = quarantine_dir.remove_file(&temp);
                return published_not_durable(&cause, &entry_id, &target);
            }
            #[cfg(unix)]
            {
                // Non-following check, same as restore: a symlink at the
                // target name must not confirm publication.
                if !path_names_identity(&target, published_identity) {
                    return published_unconfirmed(&entry_id, &target);
                }
            }
            #[cfg(windows)]
            {
                // The parent handle binds the directory, not the file at
                // the name: confirm the destination still identifies the
                // replacement captured from the temp handle before
                // reporting committed.
                let still_names = overwrite_identity.is_some_and(|expected| {
                    parent_dir.open(&file_name).ok().and_then(|opened| {
                        replacement_dacl::handle_file_identity(&opened.into_std())
                    }) == Some(expected)
                });
                if !still_names {
                    return published_unconfirmed(&entry_id, &target);
                }
            }
            ok(
                tool,
                json!({"overwritten": true, "committed": true, "entry_id": entry_id}),
            )
        }
        "restore_quarantine" => {
            let Some(entry_id) = fields.get("entry_id").and_then(Value::as_str) else {
                return error("invalid_input", "entry_id is required".to_owned());
            };
            match recover(entry_id, write_roots) {
                Ok(path) => ok(
                    tool,
                    json!({"restored": true, "committed": true, "path": path.to_string_lossy()}),
                ),
                Err(value) => with_recovery_id(value, entry_id),
            }
        }
        _ => error(
            "invalid_input",
            format!("unknown destructive operation: {tool}"),
        ),
    }
}

fn recover(entry_id: &str, roots: &[PathBuf]) -> Result<PathBuf, Value> {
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
    use crate::tests::TestWorkspace;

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

        let (result, kept, _target_bytes) =
            overwrite_a_restricted_target("overwrite-mode", |target| {
                fs::set_permissions(target, fs::Permissions::from_mode(0o600))
                    .expect("target mode");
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
        let (result, kept, _target_bytes) =
            overwrite_a_restricted_target("overwrite-dacl", |target| {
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
        create_durable_parents(&root, &base, Path::new("a/b/doc.ptz"))
            .expect("recreate two parents");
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
            fs::read(base.join(quarantine.join(format!("{fresh}.bin"))))
                .expect("fresh staged bytes"),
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
            replacement_dacl::dacl_is_protected(&base.join(QUARANTINE_DIR))
                .expect("quarantine dacl"),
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
        let (id, _, _) =
            create_recovery_record(&quarantine_dir, "other.ptz", "delete_file", || {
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
}
