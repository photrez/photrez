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
use std::path::{Path, PathBuf};
#[cfg(test)]
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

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

fn quarantine_root_for(path: &Path, roots: &[PathBuf]) -> Result<PathBuf, Value> {
    // Keep quarantine on the same root as the target so staging cannot cross a
    // filesystem boundary. Pick the deepest match when roots are nested.
    let root = roots
        .iter()
        .filter(|root| fs::canonicalize(root).is_ok_and(|root| path.starts_with(&root)))
        .max_by_key(|root| root.components().count())
        .ok_or_else(|| {
            error(
                "path_outside_root",
                "no write root contains the path".to_owned(),
            )
        })?;
    Ok(root.join(QUARANTINE_DIR))
}

fn new_id() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("{:x}-{:x}", std::process::id(), nanos)
}

fn stage(path: &Path, operation: &str, roots: &[PathBuf]) -> Result<String, Value> {
    let quarantine = quarantine_root_for(path, roots)?;
    let id = new_id();
    let staged = quarantine.join(format!("{id}.bin"));
    let metadata = quarantine.join(format!("{id}.json"));
    fs::create_dir_all(&quarantine).map_err(|cause| {
        error(
            "recovery_failed",
            format!("cannot stage file for recovery: {cause}"),
        )
    })?;
    fs::rename(path, &staged).map_err(|cause| {
        let _ = fs::remove_file(&metadata);
        error(
            "recovery_failed",
            format!("cannot stage file for recovery: {cause}"),
        )
    })?;
    let entry = Entry {
        original: path.to_owned(),
        quarantine: quarantine.clone(),
    };
    #[cfg(test)]
    if FAIL_STAGE_METADATA.swap(false, Ordering::SeqCst) {
        return Err(stage_metadata_failed(
            path,
            &staged,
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
    if let Err(metadata_error) = fs::write(&metadata, metadata_bytes) {
        return Err(stage_metadata_failed(
            path,
            &staged,
            &entry,
            &id,
            &metadata_error.to_string(),
        ));
    }
    entries()
        .lock()
        .map_err(|_| error("internal", "recovery index lock was poisoned".to_owned()))?
        .insert(
            id.clone(),
            Entry {
                original: path.to_owned(),
                quarantine: quarantine.clone(),
            },
        );
    Ok(id)
}

/// A metadata write failed after the original moved into quarantine. Move the
/// original back; if that fails too, keep the staged file and index an entry
/// so `restore_quarantine` can retry with the returned id.
fn stage_metadata_failed(
    path: &Path,
    staged: &Path,
    entry: &Entry,
    id: &str,
    cause: &str,
) -> Value {
    match fs::rename(staged, path) {
        Ok(()) => error(
            "recovery_failed",
            format!("cannot write recovery metadata: {cause}; original restored"),
        ),
        Err(restore_error) => {
            if let Ok(mut index) = entries().lock() {
                index.insert(id.to_owned(), entry.clone());
            }
            error(
                "recovery_failed",
                format!(
                    "cannot write recovery metadata: {cause}; rollback failed: {restore_error}; original kept in quarantine as entry {id}"
                ),
            )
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
            let temp = target.with_extension("photrez-temp");
            if let Err(write_error) =
                fs::write(&temp, &bytes).and_then(|()| fs::rename(&temp, &target))
            {
                let _ = fs::remove_file(&temp);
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
}
