use std::path::{Path, PathBuf};

use serde_json::{Value, json};
pub(super) fn error(code: &'static str, message: String) -> Value {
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
pub(super) fn pre_stage_failed(message: String) -> Value {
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
pub(super) fn pre_consume_failed(message: String) -> Value {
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

pub(super) fn ok(operation: &str, result: Value) -> Value {
    json!({"ok": true, "operation": operation, "result": result})
}

// A restore failure must name its recovery entry. There is no operation to
// list pending entries, so the caller cannot rediscover the id on its own.
pub(super) fn with_recovery_id(mut response: Value, entry_id: &str) -> Value {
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
pub(super) fn shell_quote_path(path: &Path) -> String {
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
pub(super) fn post_stage_failed(response: Value, entry_id: &str, write_root: &Path) -> Value {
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
pub(super) fn published_not_durable(
    cause: &std::io::Error,
    entry_id: &str,
    target: &Path,
) -> Value {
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
pub(super) fn published_unconfirmed(entry_id: &str, target: &Path) -> Value {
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
pub(super) fn restored_not_durable(
    cause: &std::io::Error,
    entry_id: &str,
    original: &Path,
) -> Value {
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

pub(super) fn write_failed(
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
