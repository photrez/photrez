//! The refusal shape shared by the headless adapter, the MCP binary, and the
//! editor bridge.

use std::error::Error;
use std::fmt;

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
    pub fn to_result(&self, operation: &str) -> serde_json::Value {
        serde_json::json!({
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

/// The caller guidance that accompanies a refusal code.
pub fn next_action(code: &'static str) -> &'static str {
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
