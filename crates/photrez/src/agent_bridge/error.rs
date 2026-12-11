use std::sync::mpsc::Sender;

use serde_json::{Value, json};
pub(super) fn error(code: &str, message: &str) -> Value {
    let next_action = match code {
        "ui_unavailable" => "Connect assistive technology to the editor or retry on a later frame.",
        "consent_required" => "Grant read or write access in the editor consent dialog.",
        "consent_expired" => "Grant access again in the editor consent dialog.",
        "version_conflict" => "Read state again and retry with the new document_version.",
        "document_conflict" => "Read state again for the active document and retry.",
        "text_edit_open" => "Finish or cancel the text edit, then retry.",
        "no_document" => "Open a document and retry.",
        "session_unknown" => "Start a new live session from the editor.",
        "token_rejected" => "Use the token from the current handshake file.",
        "request_timeout" => {
            "The outcome is unknown: the editor may still apply this write. Read the document state before retrying."
        }
        _ => "Check the request and retry.",
    };
    json!({"ok": false, "error": {"code": code, "message": message, "next_action": next_action}})
}

/// The crop budgets are shared with the headless adapter, which reports a
/// `OperationError`. The bridge returns that refusal without rebuilding it.
pub(super) fn operation_error(error: photrez_core::operation::OperationError) -> Value {
    json!({
        "ok": false,
        "error": {
            "code": error.code,
            "message": error.message,
            "next_action": error.next_action,
        },
    })
}

pub(super) fn respond(reply: Sender<Value>, value: Value) {
    let _ = reply.send(value);
}
