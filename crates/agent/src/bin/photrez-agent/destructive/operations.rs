use std::path::{Path, PathBuf};

#[cfg(test)]
use std::io::{Read, Write};
#[cfg(test)]
use std::sync::atomic::Ordering;

use cap_std::fs::Dir;
#[cfg(windows)]
use cap_std::fs::OpenOptions;
use serde_json::{Value, json};

use super::error::{
    error, ok, post_stage_failed, pre_consume_failed, published_not_durable, published_unconfirmed,
    with_recovery_id, write_failed,
};
#[cfg(test)]
use super::faults::*;
#[cfg(windows)]
use super::platform::replacement_dacl;
use super::platform::{create_replacement_file, open_source_nonblocking};
#[cfg(unix)]
use super::platform::{preserve_replacement_policy, read_replacement_policy};
#[cfg(unix)]
use super::publish::path_names_identity;
use super::publish::{
    finish_publication, link_no_replace, no_replace_supported, open_destination_parent,
};
use super::quarantine::{quarantine_handle, recover, stage, try_new_id};
use super::roots::{canonical_in, root_dir_for, write_root_for};
use super::token::{consume, store_token};
/// Open a validated source through a retained root handle. A symlink swapped
/// in after validation is rejected instead of being followed outside the read
/// root. The caller streams from this handle, so a large source is never held
/// in memory as a whole.
pub(super) fn read_authorized_source(
    dir: &Dir,
    relative: &Path,
) -> Result<cap_std::fs::File, Value> {
    let kind = dir
        .symlink_metadata(relative)
        .map_err(|cause| error("invalid_input", format!("cannot read source: {cause}")))?;
    if !kind.file_type().is_file() {
        return Err(error(
            "invalid_input",
            "source is not a regular file".to_owned(),
        ));
    }
    let file = open_source_nonblocking(dir, relative)
        .map_err(|cause| error("invalid_input", format!("cannot read source: {cause}")))?;
    let opened = file
        .metadata()
        .map_err(|cause| error("invalid_input", format!("cannot read source: {cause}")))?;
    if !opened.file_type().is_file() {
        return Err(error(
            "invalid_input",
            "source is not a regular file".to_owned(),
        ));
    }
    Ok(file)
}

/// Stream a validated source into the reserved temporary file. The test
/// injection stops after one chunk so cleanup can be checked deterministically.
#[cfg(test)]
pub(super) fn copy_source(
    source: &mut cap_std::fs::File,
    temp: &mut cap_std::fs::File,
) -> std::io::Result<()> {
    if FAIL_SOURCE_COPY.swap(false, Ordering::SeqCst) {
        let mut chunk = [0u8; 8];
        let count = source.read(&mut chunk)?;
        temp.write_all(&chunk[..count])?;
        return Err(std::io::Error::other("injected source copy failure"));
    }
    std::io::copy(source, temp).map(|_| ())
}

#[cfg(not(test))]
pub(super) fn copy_source(
    source: &mut cap_std::fs::File,
    temp: &mut cap_std::fs::File,
) -> std::io::Result<()> {
    std::io::copy(source, temp).map(|_| ())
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
            // A confirmation must never authorize a quarantined recovery file.
            if let Err(value) = root_dir_for(&canonical, write_roots) {
                return value;
            }
            let token = match try_new_id() {
                Ok(token) => token,
                Err(cause) => {
                    return error(
                        "internal",
                        format!("cannot generate confirmation token: {cause}"),
                    );
                }
            };
            let root = match write_root_for(&canonical, write_roots) {
                Ok(root) => root,
                Err(value) => return value,
            };
            if let Err(value) = store_token(&root, &token, operation, &canonical) {
                return value;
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
            if let Err(value) = consume(token, "delete_file", &canonical, write_roots) {
                return value;
            }
            match stage(&canonical, "delete_file", write_roots) {
                Ok(entry_id) => ok(
                    tool,
                    json!({"deleted": true, "committed": true, "entry_id": entry_id}),
                ),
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
            let (write_dir, _, _) = match root_dir_for(&target, write_roots) {
                Ok(parts) => parts,
                Err(value) => return value,
            };
            let Ok(write_root) = write_root_for(&target, write_roots) else {
                return error("internal", "write root changed during overwrite".to_owned());
            };
            // Prepare and verify the quarantine directory before the token is
            // spent. The probe and every later temp operation use this handle.
            let quarantine_dir = match quarantine_handle(&write_dir, &write_root, true) {
                Ok(dir) => dir,
                Err(cause) => {
                    return pre_consume_failed(format!(
                        "cannot prepare the staging directory: {cause}"
                    ));
                }
            };
            match no_replace_supported(&quarantine_dir) {
                Ok(true) => {}
                Ok(false) => {
                    let mut response = error(
                        "unsupported_volume",
                        "overwrite_file needs hard-link publication; the write volume does not support it"
                            .to_owned(),
                    );
                    if let Some(object) = response.get_mut("error").and_then(Value::as_object_mut) {
                        object.insert(
                            "next_action".to_owned(),
                            Value::from(
                                "The confirmation token was not consumed. Retry with the same unexpired token if this write volume supports hard-link publication.",
                            ),
                        );
                    }
                    return response;
                }
                Err(value) => return value,
            }
            let (source_dir, _, source_relative) = match root_dir_for(&source, read_roots) {
                Ok(parts) => parts,
                Err(value) => return value,
            };
            let mut source_file = match read_authorized_source(&source_dir, &source_relative) {
                Ok(file) => file,
                Err(value) => return value,
            };
            if let Err(value) = consume(token, "overwrite_file", &target, write_roots) {
                return value;
            }
            let (dir, _, relative) = match root_dir_for(&target, write_roots) {
                Ok(parts) => parts,
                Err(value) => return value,
            };
            // Refuse an unreadable target before staging it. The publication
            // policy is read again from the staged file, but a target that
            // cannot supply its policy at all must not move.
            #[cfg(unix)]
            if let Err(cause) = read_replacement_policy(&dir, &relative) {
                return error(
                    "write_failed",
                    format!("cannot read target permissions: {cause}"),
                );
            }
            // The replacement temp keeps the agent's owner. Publishing it
            // over a file owned by another principal would silently change
            // owner-relative access, so refuse before staging while the
            // target is still in place.
            #[cfg(windows)]
            if let Err(cause) = replacement_dacl::require_path_agent_owner(&target) {
                let message = if cause.kind() == std::io::ErrorKind::PermissionDenied {
                    format!("cannot overwrite a file owned by another principal: {cause}")
                } else {
                    format!("cannot read target owner: {cause}")
                };
                return error("write_failed", message);
            }
            // Open via retained handle with READ_CONTROL and reject only name-surrogate reparse points pre-staging.
            #[cfg(windows)]
            if let Err(cause) = {
                use cap_std::fs::OpenOptionsExt as _;
                let mut probe_opts = OpenOptions::new();
                probe_opts
                    .access_mode(0x0002_0000)
                    .share_mode(0x1 | 0x2)
                    .custom_flags(0x0020_0000);
                dir.open_with(&relative, &probe_opts).and_then(|probe| {
                    let std_probe = probe.into_std();
                    if replacement_dacl::is_name_surrogate_reparse_point(&std_probe)? {
                        return Err(std::io::Error::new(
                            std::io::ErrorKind::InvalidData,
                            "target is a symlink or junction reparse point",
                        ));
                    }
                    replacement_dacl::require_policy_readable(&std_probe)
                })
            } {
                return error(
                    "write_failed",
                    format!("cannot read target permissions: {cause}"),
                );
            }
            // Fill an exclusive, owner-only temporary file before staging the
            // original. A failed copy removes only that file, so the target
            // stays in place. The temp lives in the verified quarantine handle,
            // so every later operation uses the directory that passed the
            // privacy check instead of resolving the name again.
            let temp = match try_new_id() {
                Ok(id) => PathBuf::from(format!("{id}.tmp")),
                Err(cause) => {
                    return error(
                        "write_failed",
                        format!("cannot allocate replacement temp id: {cause}"),
                    );
                }
            };
            let mut temp_file = match create_replacement_file(&quarantine_dir, &temp) {
                Ok(file) => file,
                Err(write_error) => {
                    return error(
                        "write_failed",
                        format!("cannot write target: {write_error}"),
                    );
                }
            };
            if let Err(cause) = copy_source(&mut source_file, &mut temp_file) {
                drop(temp_file);
                let _ = quarantine_dir.remove_file(&temp);
                return error(
                    "copy_failed",
                    format!("cannot copy source to target: {cause}"),
                );
            }
            drop(source_file);
            // The link publishes `temp`, so its contents must be on disk
            // first; a directory flush alone would not make them durable.
            if let Err(cause) = temp_file.sync_all() {
                drop(temp_file);
                let _ = quarantine_dir.remove_file(&temp);
                return error(
                    "write_failed",
                    format!("cannot flush the replacement contents: {cause}"),
                );
            }
            let entry_id = match stage(&target, "overwrite_file", write_roots) {
                Ok(id) => id,
                Err(value) => {
                    drop(temp_file);
                    let _ = quarantine_dir.remove_file(&temp);
                    return value;
                }
            };
            // The policy must come from the file that staging actually moved.
            // Another writer can replace the target after validation, so values
            // read before the rename can describe a different file. Apply the
            // staged policy and fail closed if it cannot be read or applied;
            // the original then stays recoverable by id.
            #[cfg(windows)]
            {
                // Bind the policy source to the staged original opened
                // through the retained quarantine handle, so a swapped
                // entry cannot substitute a different displaced file. The
                // target is the exclusive temp this call created in that
                // same owner-only directory.
                let staged_name = PathBuf::from(format!("{entry_id}.bin"));
                // READ_CONTROL only: the policy read must not need
                // FILE_READ_DATA on the staged original.
                let mut staged_options = OpenOptions::new();
                {
                    use cap_std::fs::OpenOptionsExt as _;
                    staged_options.access_mode(0x0002_0000);
                }
                let applied = quarantine_dir
                    .open_with(&staged_name, &staged_options)
                    .and_then(|staged_file| {
                        let staged_std = staged_file.into_std();
                        if replacement_dacl::is_name_surrogate_reparse_point(&staged_std)? {
                            return Err(std::io::Error::new(
                                std::io::ErrorKind::InvalidData,
                                "staged original is a symlink or junction reparse point",
                            ));
                        }
                        let mut temp_dacl_opts = OpenOptions::new();
                        {
                            use cap_std::fs::OpenOptionsExt as _;
                            // READ_CONTROL | WRITE_DAC | WRITE_OWNER (required for LABEL_SECURITY_INFORMATION).
                            temp_dacl_opts.access_mode(0x0002_0000 | 0x0004_0000 | 0x0008_0000);
                        }
                        let temp_dacl_handle =
                            quarantine_dir.open_with(&temp, &temp_dacl_opts)?.into_std();
                        replacement_dacl::copy_dacl_from_handle_to_handle(
                            &staged_std,
                            &temp_dacl_handle,
                        )
                    });
                if let Err(cause) = applied {
                    drop(temp_file);
                    let _ = quarantine_dir.remove_file(&temp);
                    let response = error(
                        "write_failed",
                        format!("cannot preserve target permissions: {cause}"),
                    );
                    return post_stage_failed(response, &entry_id, &write_root);
                }
            }
            #[cfg(unix)]
            {
                let staged = PathBuf::from(format!("{entry_id}.bin"));
                let applied = read_replacement_policy(&quarantine_dir, &staged).and_then(
                    |(mode, uid, gid, acl)| {
                        preserve_replacement_policy(&temp_file, mode, uid, gid, acl.as_ref())
                    },
                );
                if let Err(cause) = applied {
                    drop(temp_file);
                    let _ = quarantine_dir.remove_file(&temp);
                    let response = error(
                        "write_failed",
                        format!("cannot preserve target permissions: {cause}"),
                    );
                    return post_stage_failed(response, &entry_id, &write_root);
                }
                if let Err(cause) = temp_file.sync_all() {
                    drop(temp_file);
                    let _ = quarantine_dir.remove_file(&temp);
                    let response = error(
                        "write_failed",
                        format!("cannot flush the replacement metadata: {cause}"),
                    );
                    return post_stage_failed(response, &entry_id, &write_root);
                }
            }
            #[cfg(windows)]
            let overwrite_identity = temp_file
                .try_clone()
                .ok()
                .and_then(|cloned| replacement_dacl::handle_file_identity(&cloned.into_std()));
            drop(temp_file);
            // Retain the destination parent handle for both the link and
            // the flush, so a parent renamed in between cannot redirect
            // either operation to a different directory.
            let (parent_dir, file_name) = match open_destination_parent(&dir, &relative) {
                Ok(parts) => parts,
                Err(cause) => {
                    let _ = quarantine_dir.remove_file(&temp);
                    let response = error(
                        "write_failed",
                        format!("cannot open destination directory: {cause}"),
                    );
                    return post_stage_failed(response, &entry_id, &write_root);
                }
            };
            #[cfg(unix)]
            let published_identity = {
                use cap_std::fs::MetadataExt as _;
                quarantine_dir
                    .symlink_metadata(&temp)
                    .ok()
                    .map(|metadata| (metadata.dev(), metadata.ino()))
            };
            if let Err(write_error) =
                link_no_replace(&quarantine_dir, &temp, &parent_dir, &file_name)
            {
                let _ = quarantine_dir.remove_file(&temp);
                return write_failed(&write_error, recover(&entry_id, write_roots), &entry_id);
            }
            // The link is the publication. Only a failed link rolls back; a
            // failed directory sync leaves the replacement visible, so the
            // caller must not be told the write never happened.
            if let Err(cause) =
                finish_publication(&quarantine_dir, &temp, &parent_dir, &file_name, true)
            {
                let _ = quarantine_dir.remove_file(&temp);
                return published_not_durable(&cause, &entry_id, &target);
            }
            #[cfg(unix)]
            {
                // Non-following check, same as restore: a symlink at the
                // target name must not confirm publication.
                if !path_names_identity(&target, published_identity) {
                    return published_unconfirmed(&entry_id, &target);
                }
            }
            #[cfg(windows)]
            {
                // The parent handle binds the directory, not the file at
                // the name: confirm the destination still identifies the
                // replacement captured from the temp handle before
                // reporting committed.
                let still_names = overwrite_identity.is_some_and(|expected| {
                    parent_dir.open(&file_name).ok().and_then(|opened| {
                        replacement_dacl::handle_file_identity(&opened.into_std())
                    }) == Some(expected)
                });
                if !still_names {
                    return published_unconfirmed(&entry_id, &target);
                }
            }
            ok(
                tool,
                json!({"overwritten": true, "committed": true, "entry_id": entry_id}),
            )
        }
        "restore_quarantine" => {
            let Some(entry_id) = fields.get("entry_id").and_then(Value::as_str) else {
                return error("invalid_input", "entry_id is required".to_owned());
            };
            match recover(entry_id, write_roots) {
                Ok(path) => ok(
                    tool,
                    json!({"restored": true, "committed": true, "path": path.to_string_lossy()}),
                ),
                Err(value) => with_recovery_id(value, entry_id),
            }
        }
        _ => error(
            "invalid_input",
            format!("unknown destructive operation: {tool}"),
        ),
    }
}
