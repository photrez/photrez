//! Opt-in destructive file operations for the headless agent.
//!
//! Destructive work is disabled unless the process started with
//! `--allow-destructive`. Each action needs a single-use token issued by
//! `prepare_destructive` and bound to one operation and one canonical path.
//! Tokens and recovery metadata live under the write root so both survive a
//! process restart. Token files are reached only through a handle on that
//! root, so a symlink cannot redirect them outside it. Before any mutation, a
//! recovery record naming the original path is written under the write root;
//! then the file moves into quarantine. If writing the record fails, the
//! original stays untouched. Only this opt-in path can replace a destination:
//! with `--allow-destructive` and a valid token `overwrite_file` quarantines
//! the original before publishing replacement bytes at the same path.
//! A crash after writing the recovery record but before returning a result can
//! leave a record whose id the caller did not receive.
//! A restore that races an in-flight overwrite can publish first; the
//! overwrite then fails closed and its rollback cannot tell recovery ran. A
//! restore whose staged link survives cleanup keeps its entry, so a retry
//! reports the restored path as occupied.

mod durability;
mod error;
mod faults;
mod operations;
mod platform;
mod publish;
mod quarantine;
mod roots;
#[cfg(test)]
mod tests;
mod token;

pub use operations::execute;
pub(crate) use roots::pin_write_roots;
pub(crate) fn os_random_u128_hex() -> std::io::Result<String> {
    Ok(format!("{:032x}", quarantine::os_random_u128()?))
}

pub(super) const QUARANTINE_DIR: &str = ".photrez-quarantine";
// Tokens live beside quarantine, not inside it: a staging failure may leave a
// file named `.photrez-quarantine`, which must not block confirmation issuance.
pub(super) const TOKEN_DIR: &str = ".photrez-tokens";

pub fn is_destructive(tool: &str) -> bool {
    matches!(
        tool,
        "prepare_destructive" | "delete_file" | "overwrite_file" | "restore_quarantine"
    )
}

pub fn is_optional_field(field: &str) -> bool {
    // An omitted token must reach the dedicated confirmation_required response.
    // entry_id and source are required by their operations and stay advertised.
    matches!(field, "confirmation_token")
}
