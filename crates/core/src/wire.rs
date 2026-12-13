// Shared types that cross the host/engine boundary: the command and history
// DTOs and the error shape. Crate-private; `protocol` re-exports the items the
// host is allowed to name.

pub(crate) mod command;
pub(crate) mod history;

use std::fmt;

#[derive(Debug, Clone, PartialEq)]
pub struct ProtocolError {
    pub code: String,
    pub message: String,
}

impl fmt::Display for ProtocolError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for ProtocolError {}
