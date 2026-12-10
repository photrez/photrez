use std::error::Error;
use std::fmt;

/// Typed failures at native service boundaries.
#[derive(Debug)]
pub enum ServiceError {
    Validation(String),
    ResourceLimit(String),
    Conflict(String),
    Io(std::io::Error),
    /// The destination is already visible; only the durability step failed.
    Published(String),
    /// Bytes were published through a bound handle, but the reported
    /// pathname can no longer be confirmed to name them (for example the
    /// destination directory moved during the save).
    PublishedUnconfirmed(String),
    Internal(String),
}

impl ServiceError {
    /// The single mapping from Rust service failures to the standard codes.
    pub fn code(&self) -> &'static str {
        match self {
            Self::Validation(_) => "E_VALIDATION",
            Self::ResourceLimit(_) => "E_RESOURCE_LIMIT",
            Self::Conflict(_) => "E_CONFLICT",
            Self::Io(_) => "E_IO",
            Self::Published(_) => "E_PUBLISHED",
            Self::PublishedUnconfirmed(_) => "E_PUBLISHED_UNCONFIRMED",
            Self::Internal(_) => "E_INTERNAL",
        }
    }
}

impl fmt::Display for ServiceError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Validation(message) => write!(formatter, "Validation failed: {message}"),
            Self::ResourceLimit(message) => write!(formatter, "Resource limit exceeded: {message}"),
            Self::Conflict(message) => write!(formatter, "Conflict: {message}"),
            Self::Io(error) => write!(formatter, "I/O failed: {error}"),
            Self::Published(message) => write!(formatter, "Published file: {message}"),
            Self::PublishedUnconfirmed(message) => {
                write!(
                    formatter,
                    "Published file (location unconfirmed): {message}"
                )
            }
            Self::Internal(message) => write!(formatter, "Internal service error: {message}"),
        }
    }
}

impl Error for ServiceError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            _ => None,
        }
    }
}

impl From<std::io::Error> for ServiceError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

/// A refused operation with the fields the adapter contract promises.
///
/// The headless agent, the MCP binary and the editor bridge all report
/// refusals in this shape, so the type lives beside [`ServiceError`] rather
/// than inside one adapter.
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

#[cfg(test)]
mod tests {
    use super::ServiceError;

    #[test]
    fn standard_service_codes_are_mapped_from_typed_variants() {
        assert_eq!(
            ServiceError::Validation("bad path".into()).code(),
            "E_VALIDATION"
        );
        assert_eq!(
            ServiceError::ResourceLimit("too large".into()).code(),
            "E_RESOURCE_LIMIT"
        );
        assert_eq!(
            ServiceError::Conflict("expired handle".into()).code(),
            "E_CONFLICT"
        );
        assert_eq!(
            ServiceError::Io(std::io::Error::other("disk failure")).code(),
            "E_IO"
        );
        assert_eq!(
            ServiceError::Published("directory sync failed".into()).code(),
            "E_PUBLISHED"
        );
        assert_eq!(
            ServiceError::PublishedUnconfirmed("directory moved".into()).code(),
            "E_PUBLISHED_UNCONFIRMED"
        );
        assert_eq!(
            ServiceError::Internal("invariant".into()).code(),
            "E_INTERNAL"
        );
    }
}
