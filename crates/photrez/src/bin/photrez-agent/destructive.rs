//! Opt-in destructive file operations for the headless agent.
//!
//! Destructive work is disabled unless the process started with
//! `--allow-destructive`. Each action needs a single-use token issued by
//! `prepare_destructive` and bound to one operation and one canonical path.
//! Before any mutation, the existing file moves into a quarantine directory
//! under a write root with metadata naming its original path, so recovery is
//! possible. A failed staging leaves the original untouched.

use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
#[cfg(test)]
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use cap_std::ambient_authority;
use cap_std::fs::{Dir, OpenOptions};
use serde_json::{Value, json};

const TOKEN_TTL: Duration = Duration::from_secs(120);
const QUARANTINE_DIR: &str = ".photrez-quarantine";

/// Test-only injection for a metadata write that fails after the original has
/// been moved into quarantine. Mirrors the `fail_finalize_sync` pattern in the
/// save stream.
#[cfg(test)]
static FAIL_STAGE_METADATA: AtomicBool = AtomicBool::new(false);

#[derive(Clone)]
struct Token {
    operation: String,
    path: PathBuf,
    expires: Instant,
}

#[derive(Clone)]
struct Entry {
    original: PathBuf,
    quarantine: PathBuf,
}

static TOKENS: OnceLock<Mutex<HashMap<String, Token>>> = OnceLock::new();
static ENTRIES: OnceLock<Mutex<HashMap<String, Entry>>> = OnceLock::new();

fn tokens() -> &'static Mutex<HashMap<String, Token>> {
    TOKENS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn entries() -> &'static Mutex<HashMap<String, Entry>> {
    ENTRIES.get_or_init(|| Mutex::new(HashMap::new()))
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
    matches!(field, "confirmation_token" | "entry_id" | "source")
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
        "recovery_failed" => "The file was not changed. Check the quarantine directory and retry.",
        _ => "Check the request and retry.",
    };
    json!({
        "ok": false,
        "error": {"code": code, "message": message, "next_action": next_action},
    })
}

fn ok(operation: &str, result: Value) -> Value {
    json!({"ok": true, "operation": operation, "result": result})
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
            let detail = value
                .get("error")
                .and_then(|error| error.get("message"))
                .and_then(Value::as_str)
                .unwrap_or("unknown recovery error");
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

/// Select the write root that contains `path`. Pick the deepest match when
/// roots are nested, so staging stays on the target filesystem.
fn select_write_root<'a>(path: &Path, roots: &'a [PathBuf]) -> Result<&'a PathBuf, Value> {
    roots
        .iter()
        .filter(|root| fs::canonicalize(root).is_ok_and(|root| path.starts_with(&root)))
        .max_by_key(|root| root.components().count())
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
fn root_dir_for(path: &Path, roots: &[PathBuf]) -> Result<(Dir, PathBuf, PathBuf), Value> {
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
    let dir = Dir::open_ambient_dir(&root, ambient_authority()).map_err(|cause| {
        error(
            "recovery_failed",
            format!("cannot open write root: {cause}"),
        )
    })?;
    Ok((dir, root, relative.to_owned()))
}

/// Create a file exclusively under `dir`. A second call at the same path fails
/// instead of replacing a file another writer published there.
fn create_new_file(dir: &Dir, path: &Path) -> std::io::Result<cap_std::fs::File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    dir.open_with(path, &options)
}

/// Publish `from` at `to` only while `to` is absent. A hard link cannot replace
/// an existing directory entry, and removing `from` leaves one published file.
fn publish_no_replace(dir: &Dir, from: &Path, to: &Path) -> std::io::Result<()> {
    dir.hard_link(from, dir, to)?;
    dir.remove_file(from)
}

fn new_id() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("{:x}-{:x}", std::process::id(), nanos)
}

fn stage(path: &Path, operation: &str, roots: &[PathBuf]) -> Result<String, Value> {
    let (dir, root, relative) = root_dir_for(path, roots)?;
    let quarantine = Path::new(QUARANTINE_DIR);
    let quarantine_root = root.join(quarantine);
    let id = new_id();
    let staged = quarantine.join(format!("{id}.bin"));
    let metadata = quarantine.join(format!("{id}.json"));
    dir.create_dir_all(quarantine).map_err(|cause| {
        error(
            "recovery_failed",
            format!("cannot stage file for recovery: {cause}"),
        )
    })?;
    dir.rename(&relative, &dir, &staged).map_err(|cause| {
        let _ = dir.remove_file(&metadata);
        error(
            "recovery_failed",
            format!("cannot stage file for recovery: {cause}"),
        )
    })?;
    let entry = Entry {
        original: path.to_owned(),
        quarantine: quarantine_root,
    };
    #[cfg(test)]
    if FAIL_STAGE_METADATA.swap(false, Ordering::SeqCst) {
        return Err(stage_metadata_failed(
            &dir,
            &staged,
            &relative,
            &entry,
            &id,
            "injected metadata failure",
        ));
    }
    let metadata_bytes = serde_json::to_vec(&json!({
        "entry_id": id,
        "original": path.to_string_lossy(),
        "operation": operation,
    }))
    .unwrap_or_default();
    let metadata_write =
        create_new_file(&dir, &metadata).and_then(|mut file| file.write_all(&metadata_bytes));
    if let Err(metadata_error) = metadata_write {
        return Err(stage_metadata_failed(
            &dir,
            &staged,
            &relative,
            &entry,
            &id,
            &metadata_error.to_string(),
        ));
    }
    entries()
        .lock()
        .map_err(|_| error("internal", "recovery index lock was poisoned".to_owned()))?
        .insert(id.clone(), entry);
    Ok(id)
}

/// A metadata write failed after the original moved into quarantine. Publish
/// the staged original back only while its path is absent. If another writer
/// published there, keep both files and index the staged original so
/// `restore_quarantine` can retry with the returned id.
fn stage_metadata_failed(
    dir: &Dir,
    staged: &Path,
    relative: &Path,
    entry: &Entry,
    id: &str,
    cause: &str,
) -> Value {
    match publish_no_replace(dir, staged, relative) {
        Ok(()) => error(
            "recovery_failed",
            format!("cannot write recovery metadata: {cause}; original restored"),
        ),
        Err(restore_error) => {
            if let Ok(mut index) = entries().lock() {
                index.insert(id.to_owned(), entry.clone());
            }
            let mut response = error(
                "recovery_failed",
                format!(
                    "cannot write recovery metadata: {cause}; rollback failed: {restore_error}; original kept in quarantine as entry {id}"
                ),
            );
            if let Some(object) = response.get_mut("error").and_then(Value::as_object_mut) {
                object.insert("entry_id".to_owned(), Value::from(id));
            }
            response
        }
    }
}

fn consume(token: &str, operation: &str, path: &Path) -> Result<(), Value> {
    let mut tokens = tokens()
        .lock()
        .map_err(|_| error("internal", "confirmation lock was poisoned".to_owned()))?;
    let Some(candidate) = tokens.get(token).cloned() else {
        return Err(error(
            "confirmation_replay",
            "the confirmation token is unknown or already used".to_owned(),
        ));
    };
    if candidate.expires <= Instant::now() {
        tokens.remove(token);
        return Err(error(
            "confirmation_expired",
            "the confirmation token has expired".to_owned(),
        ));
    }
    if candidate.operation != operation || candidate.path != path {
        return Err(error(
            "confirmation_mismatch",
            "the confirmation token does not match this operation and path".to_owned(),
        ));
    }
    tokens.remove(token);
    Ok(())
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
            let token = new_id();
            {
                let mut store = match tokens().lock() {
                    Ok(store) => store,
                    Err(_) => {
                        return error("internal", "confirmation lock was poisoned".to_owned());
                    }
                };
                store.insert(
                    token.clone(),
                    Token {
                        operation: operation.to_owned(),
                        path: canonical.clone(),
                        expires: Instant::now() + ttl(),
                    },
                );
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
            if let Err(value) = consume(token, "delete_file", &canonical) {
                return value;
            }
            match stage(&canonical, "delete_file", write_roots) {
                Ok(entry_id) => ok(tool, json!({"deleted": true, "entry_id": entry_id})),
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
            if let Err(value) = consume(token, "overwrite_file", &target) {
                return value;
            }
            let bytes = match fs::read(&source) {
                Ok(bytes) => bytes,
                Err(read_error) => {
                    return error("invalid_input", format!("cannot read source: {read_error}"));
                }
            };
            let entry_id = match stage(&target, "overwrite_file", write_roots) {
                Ok(id) => id,
                Err(value) => return value,
            };
            let (dir, _, relative) = match root_dir_for(&target, write_roots) {
                Ok(parts) => parts,
                Err(value) => return value,
            };
            let temp = Path::new(QUARANTINE_DIR).join(format!("{entry_id}.tmp"));
            let temp_file = dir
                .create_dir_all(QUARANTINE_DIR)
                .and_then(|()| create_new_file(&dir, &temp));
            let mut temp_file = match temp_file {
                Ok(file) => file,
                Err(write_error) => {
                    return write_failed(&write_error, recover(&entry_id), &entry_id);
                }
            };
            let write_result = temp_file.write_all(&bytes);
            drop(temp_file);
            let write_result =
                write_result.and_then(|()| publish_no_replace(&dir, &temp, &relative));
            if let Err(write_error) = write_result {
                let _ = dir.remove_file(&temp);
                return write_failed(&write_error, recover(&entry_id), &entry_id);
            }
            ok(tool, json!({"overwritten": true, "entry_id": entry_id}))
        }
        "restore_quarantine" => {
            let Some(entry_id) = fields.get("entry_id").and_then(Value::as_str) else {
                return error("invalid_input", "entry_id is required".to_owned());
            };
            match recover(entry_id) {
                Ok(path) => ok(
                    tool,
                    json!({"restored": true, "path": path.to_string_lossy()}),
                ),
                Err(value) => value,
            }
        }
        _ => error(
            "invalid_input",
            format!("unknown destructive operation: {tool}"),
        ),
    }
}

fn recover(entry_id: &str) -> Result<PathBuf, Value> {
    // Read the entry's own quarantine location. Leave the entry in the index
    // until the restore succeeds, so every failure stays retryable.
    let (quarantine, original) = {
        let index = entries()
            .lock()
            .map_err(|_| error("internal", "recovery index lock was poisoned".to_owned()))?;
        let entry = index
            .get(entry_id)
            .ok_or_else(|| error("invalid_input", format!("unknown entry: {entry_id}")))?;
        (entry.quarantine.clone(), entry.original.clone())
    };
    let staged = quarantine.join(format!("{entry_id}.bin"));
    let metadata = quarantine.join(format!("{entry_id}.json"));
    if original.exists() {
        return Err(error(
            "output_exists",
            "the original path is occupied; refusing to overwrite it".to_owned(),
        ));
    }
    if let Some(parent) = original.parent() {
        fs::create_dir_all(parent).map_err(|e| {
            error(
                "recovery_failed",
                format!("cannot recreate parent directory: {e}"),
            )
        })?;
    }
    fs::rename(&staged, &original)
        .map_err(|e| error("recovery_failed", format!("cannot restore file: {e}")))?;
    let _ = fs::remove_file(&metadata);
    entries()
        .lock()
        .map_err(|_| error("internal", "recovery index lock was poisoned".to_owned()))?
        .remove(entry_id);
    Ok(original)
}

#[cfg(test)]
mod tests {
    use super::*;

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

    /// RED proof: the old path deleted the staged file after a metadata write
    /// failure, destroying the only copy of the original.
    #[test]
    fn metadata_failure_restores_the_original_instead_of_deleting_it() {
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

    fn test_dir() -> (PathBuf, Dir) {
        let base = std::env::temp_dir().join(format!("photrez-fixer-{}", new_id()));
        fs::create_dir_all(&base).expect("create test root");
        let base = fs::canonicalize(&base).expect("canonicalize test root");
        let dir = Dir::open_ambient_dir(&base, ambient_authority()).expect("open test root");
        (base, dir)
    }

    /// RED proof: the fixed-sibling `fs::write` replaced or followed a file
    /// created at that path by another writer. With that behavior the second
    /// create would succeed and the first bytes would be lost. Green:
    /// `create_new` refuses the occupied path and keeps the original bytes.
    #[test]
    fn create_new_file_refuses_to_replace_a_sibling() {
        let (base, dir) = test_dir();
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
        let (base, dir) = test_dir();
        let from = Path::new("new.bin");
        let to = Path::new("target.bin");
        create_new_file(&dir, from)
            .and_then(|mut file| file.write_all(b"new bytes"))
            .expect("temp is created");
        fs::write(base.join(to), b"other writer").expect("other writer publishes first");

        assert!(
            publish_no_replace(&dir, from, to).is_err(),
            "occupied destination is refused"
        );
        assert_eq!(
            fs::read(base.join(to)).expect("published file kept"),
            b"other writer"
        );
        assert_eq!(fs::read(base.join(from)).expect("temp kept"), b"new bytes");

        fs::remove_file(base.join(to)).expect("remove the other writer's file");
        publish_no_replace(&dir, from, to).expect("publish once the path is free");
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

    /// RED proof: the old `fs::rename(staged, path)` in `stage_metadata_failed`
    /// replaced the file another writer published at the vacated path and
    /// destroyed the only staged copy; the assertions on both files would
    /// fail. Green: the hard link is refused, both files stay, the recovery id
    /// is returned, and the entry remains retryable until restoration works.
    #[test]
    fn metadata_failure_keeps_both_files_when_the_target_is_occupied() {
        let (base, dir) = test_dir();
        let quarantine = Path::new(QUARANTINE_DIR);
        dir.create_dir_all(quarantine).expect("quarantine exists");
        let staged = quarantine.join("meta-entry.bin");
        let relative = Path::new("target.ptz");
        create_new_file(&dir, &staged)
            .and_then(|mut file| file.write_all(b"original bytes"))
            .expect("staged original exists");
        fs::write(base.join(relative), b"other writer").expect("other writer publishes first");

        let entry = Entry {
            original: base.join(relative),
            quarantine: base.join(quarantine),
        };
        let response = stage_metadata_failed(
            &dir,
            &staged,
            relative,
            &entry,
            "meta-entry",
            "metadata denied",
        );
        assert_eq!(response["error"]["code"], "recovery_failed");
        assert_eq!(response["error"]["entry_id"], "meta-entry");
        assert_eq!(
            fs::read(base.join(relative)).expect("published file kept"),
            b"other writer"
        );
        assert_eq!(
            fs::read(base.join(&staged)).expect("staged original kept"),
            b"original bytes"
        );
        assert!(
            entries().lock().expect("index").contains_key("meta-entry"),
            "staged original is indexed for retry"
        );

        assert!(
            recover("meta-entry").is_err(),
            "recovery refuses an occupied original"
        );
        assert!(
            entries().lock().expect("index").contains_key("meta-entry"),
            "failed recovery leaves the entry in place"
        );

        fs::remove_file(base.join(relative)).expect("remove the other writer's file");
        let restored = recover("meta-entry").expect("restore once the path is free");
        assert_eq!(restored, base.join(relative));
        assert_eq!(
            fs::read(&restored).expect("original restored"),
            b"original bytes"
        );
        assert!(
            !entries().lock().expect("index").contains_key("meta-entry"),
            "successful recovery removes the entry"
        );
        let _ = fs::remove_dir_all(&base);
    }
}
