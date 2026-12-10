use std::path::Path;

use photrez_storage::error::ServiceError;

pub use photrez_core::operation::OperationError;
pub(crate) use photrez_core::operation::next_action;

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
    use photrez_storage::error::ServiceError;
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
