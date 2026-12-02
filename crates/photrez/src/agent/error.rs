use std::error::Error;
use std::fmt;

use serde_json::{Value, json};

use crate::services::error::ServiceError;

/// A refused operation with the fields the adapter contract promises.
#[derive(Debug)]
pub struct OperationError {
    pub code: &'static str,
    pub message: String,
    pub next_action: &'static str,
}

impl fmt::Display for OperationError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl Error for OperationError {}

impl OperationError {
    /// The adapter result for a failed operation.
    pub fn to_result(&self, operation: &str) -> Value {
        json!({
            "operation": operation,
            "ok": false,
            "changed": false,
            "document_id": null,
            "changes": [],
            "document_version": null,
            "output_path": null,
            "error": {
                "code": self.code,
                "message": self.message,
                "next_action": self.next_action,
            },
        })
    }
}

pub(super) fn next_action(code: &'static str) -> &'static str {
    match code {
        "unknown_layer" => "Run inspect_document and use a layer_id from its layers list.",
        "path_outside_root" => "Add the directory to --read-root or --write-root and retry.",
        "output_exists" => "Choose a new output path; agent writes never replace a file.",
        "save_in_progress" => "Wait for the active save to finish, then retry.",
        "resource_limit" => "Use a smaller document or raise the documented archive limit.",
        "write_failed" => "Check that the write root exists and is writable, then retry.",
        "invalid_input" => "Check the input path and document format, then retry.",
        _ => "Report this failure with the operation and input path.",
    }
}

pub(super) fn map_error(
    error: &ServiceError,
    operation: &str,
    io_code: &'static str,
) -> OperationError {
    let code = match error {
        ServiceError::ResourceLimit(_) => "resource_limit",
        // Both cases arrive as Conflict; only the active-save message asks
        // the caller to wait instead of choosing another output path.
        ServiceError::Conflict(message) if message.contains("save session") => "save_in_progress",
        ServiceError::Conflict(_) => "output_exists",
        ServiceError::Validation(message) if message.contains("outside the configured") => {
            "path_outside_root"
        }
        ServiceError::Validation(_) => "invalid_input",
        ServiceError::Io(_) => io_code,
        ServiceError::Internal(_) => "internal",
    };
    OperationError {
        code,
        message: format!("{operation}: {error}"),
        next_action: next_action(code),
    }
}

#[cfg(test)]
mod tests {
    use super::{map_error, next_action};
    use crate::services::error::ServiceError;

    #[test]
    fn active_save_conflict_is_not_reported_as_an_existing_output() {
        // RED before fix: every Conflict mapped to output_exists, so a caller
        // blocked by a live save was told to choose another output path.
        // GREEN: the active save gets its own retry guidance, while an
        // occupied destination keeps output_exists.
        let active = map_error(
            &ServiceError::Conflict("A save session already uses this target".into()),
            "save",
            "write_failed",
        );
        assert_eq!(active.code, "save_in_progress");
        assert_eq!(active.next_action, next_action("save_in_progress"));

        let existing = map_error(
            &ServiceError::Conflict("Destination already exists".into()),
            "save",
            "write_failed",
        );
        assert_eq!(existing.code, "output_exists");
        assert_eq!(existing.next_action, next_action("output_exists"));
    }
}
