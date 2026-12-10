use std::error::Error;
use std::fmt;
use std::path::Path;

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
        "resource_limit" => {
            "Use a smaller document or image; the archive limits are compiled in and cannot be raised."
        }
        "write_failed" => "Check that the write root exists and is writable, then retry.",
        "published" => "The output file is already written; verify it before retrying.",
        "published_unconfirmed" => {
            "The file was written, but the reported path may no longer name it; locate the moved destination before retrying."
        }
        "invalid_input" => "Correct the input named in the message, then retry.",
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
        ServiceError::Conflict(message)
            if message.contains("no longer beneath the approved root") =>
        {
            "path_outside_root"
        }
        ServiceError::Conflict(_) => "output_exists",
        ServiceError::Validation(message) if message.contains("outside the configured") => {
            "path_outside_root"
        }
        ServiceError::Validation(_) => "invalid_input",
        ServiceError::Io(_) => io_code,
        ServiceError::Published(_) => "published",
        ServiceError::PublishedUnconfirmed(_) => "published_unconfirmed",
        ServiceError::Internal(_) => "internal",
    };
    OperationError {
        code,
        message: format!("{operation}: {error}"),
        next_action: next_action(code),
    }
}

/// Like [`map_error`], but a post-publication failure names the output that is
/// already visible so the caller does not retry as if nothing was written.
pub(super) fn map_error_with_output(
    error: &ServiceError,
    operation: &str,
    io_code: &'static str,
    output: &Path,
) -> OperationError {
    let mut mapped = map_error(error, operation, io_code);
    if matches!(error, ServiceError::Published(_)) {
        mapped.message = format!("{operation}: {error}; output_path: {}", output.display());
    }
    mapped
}

#[cfg(test)]
mod tests {
    use super::{map_error, map_error_with_output, next_action};
    use crate::services::error::ServiceError;
    use std::path::Path;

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

    #[test]
    fn a_post_publication_failure_names_the_published_output() {
        // RED before fix: the directory-sync failure surfaced as `internal`
        // with no path, so a caller could retry and meet its own published
        // file as an occupied destination.
        // GREEN: the failure keeps its own code and names the visible output;
        // pre-publication failures keep the ordinary message.
        let published = map_error_with_output(
            &ServiceError::Published("directory sync failed".into()),
            "render_document",
            "write_failed",
            Path::new("/out/render.png"),
        );
        assert_eq!(published.code, "published");
        assert_eq!(published.next_action, next_action("published"));
        assert!(
            published.message.contains("/out/render.png"),
            "{}",
            published.message
        );

        let io = map_error_with_output(
            &ServiceError::Io(std::io::Error::other("disk full")),
            "render_document",
            "write_failed",
            Path::new("/out/render.png"),
        );
        assert_eq!(io.code, "write_failed");
        assert!(!io.message.contains("output_path"));
    }
}
