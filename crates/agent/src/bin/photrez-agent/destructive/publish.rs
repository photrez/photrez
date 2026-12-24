use std::path::{Path, PathBuf};

use cap_std::fs::Dir;
use serde_json::Value;
#[cfg(test)]
use std::sync::atomic::Ordering;

use super::durability::{create_new_file, sync_parent_entry};
use super::error::pre_consume_failed;
#[cfg(test)]
#[cfg(test)]
use super::faults::*;
use super::quarantine::{stage_original, try_new_id};
/// Link `from` at `to` without replacing an existing entry. The two names may
/// live in different verified directory handles.
pub(super) fn link_no_replace(
    from_dir: &Dir,
    from: &Path,
    to_dir: &Dir,
    to: &Path,
) -> std::io::Result<()> {
    #[cfg(test)]
    let injected = FAIL_HARD_LINK.with(|flag| flag.replace(false));
    #[cfg(not(test))]
    let injected = false;
    if injected {
        return Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "injected hard-link failure",
        ));
    }
    #[cfg(test)]
    if FAIL_HARD_LINK_TRANSIENT.with(|flag| flag.replace(false)) {
        return Err(std::io::Error::other(
            "injected transient hard-link failure",
        ));
    }
    #[cfg(test)]
    if FAIL_HARD_LINK_PERMISSION.with(|flag| flag.replace(false)) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "injected permission failure",
        ));
    }
    from_dir.hard_link(from, to_dir, to)
}

/// Resolve the destination parent directory handle and file name for a
/// publication. The same handle is retained for the link and the flush,
/// so a parent renamed between the two cannot redirect either operation
/// to a different directory that took its pathname.
pub(super) fn open_destination_parent(to_dir: &Dir, to: &Path) -> std::io::Result<(Dir, PathBuf)> {
    let parent = to
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let file_name = to.file_name().ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "destination has no file name",
        )
    })?;
    Ok((to_dir.open_dir(parent)?, PathBuf::from(file_name)))
}

/// Make the published name durable before the source link is removed. A crash
/// after this returns cannot lose the name the caller was told exists, and a
/// failed sync keeps the source link and recovery record available.
pub(super) fn finish_publication(
    from_dir: &Dir,
    from: &Path,
    parent_dir: &Dir,
    file_name: &Path,
    remove_source: bool,
) -> std::io::Result<()> {
    #[cfg(test)]
    if FAIL_PUBLISH_SYNC.swap(false, Ordering::SeqCst) {
        return Err(std::io::Error::other("injected publication sync failure"));
    }
    sync_parent_entry(parent_dir, file_name)?;
    // The destination is live once the link exists. A failed cleanup of the
    // source temp must not be reported as a publication failure. Restore
    // keeps the source name until the reported path is confirmed, so its
    // caller passes remove_source=false and cleans up itself.
    if remove_source {
        #[cfg(test)]
        let cleanup = if FAIL_PUBLISH_CLEANUP.swap(false, Ordering::SeqCst) {
            Err(std::io::Error::other("injected publish cleanup failure"))
        } else {
            from_dir.remove_file(from)
        };
        #[cfg(not(test))]
        let cleanup = from_dir.remove_file(from);
        let _ = cleanup;
    }
    Ok(())
}

/// True when `relative` under `dest_dir` names the same file as `staged`
/// under `staged_dir`. Both sides resolve through their retained directory
/// handles, never the process working directory. Used to tell a restore
/// retry's own earlier link apart from another writer's occupant: only the
/// former may skip relinking and retry just the directory sync.
#[allow(unsafe_code)]
pub(super) fn destination_names_staged(
    dest_dir: &Dir,
    relative: &Path,
    staged_dir: &Dir,
    staged: &Path,
) -> bool {
    #[cfg(unix)]
    {
        use cap_std::fs::MetadataExt as _;
        let identity = |dir: &Dir, name: &Path| {
            dir.symlink_metadata(name)
                .ok()
                .map(|metadata| (metadata.dev(), metadata.ino()))
        };
        identity(dest_dir, relative).is_some()
            && identity(dest_dir, relative) == identity(staged_dir, staged)
    }
    #[cfg(windows)]
    {
        // A symbolic-link occupant opens onto its target's identity, so it
        // would look like our own link; refuse it before opening anything.
        if dest_dir
            .symlink_metadata(relative)
            .is_ok_and(|metadata| metadata.file_type().is_symlink())
        {
            return false;
        }
        // `MetadataExt::file_index` is unstable, so read the volume serial
        // and 64-bit file index through a handle instead. FILETIME is two
        // DWORDs in the SDK layout; u64 fields would shift every later
        // field and compare the wrong words.
        #[repr(C)]
        struct ByHandleFileInformation {
            file_attributes: u32,
            creation_time: [u32; 2],
            last_access_time: [u32; 2],
            last_write_time: [u32; 2],
            volume_serial_number: u32,
            file_size_high: u32,
            file_size_low: u32,
            number_of_links: u32,
            file_index_high: u32,
            file_index_low: u32,
        }
        unsafe extern "system" {
            fn GetFileInformationByHandle(
                handle: *mut std::ffi::c_void,
                information: *mut ByHandleFileInformation,
            ) -> i32;
        }
        fn identity(dir: &Dir, name: &Path) -> Option<(u32, u32, u32)> {
            use std::os::windows::io::AsRawHandle as _;
            let file = dir.open(name).ok()?.into_std();
            let mut info = ByHandleFileInformation {
                file_attributes: 0,
                creation_time: [0; 2],
                last_access_time: [0; 2],
                last_write_time: [0; 2],
                volume_serial_number: 0,
                file_size_high: 0,
                file_size_low: 0,
                number_of_links: 0,
                file_index_high: 0,
                file_index_low: 0,
            };
            // SAFETY: the handle is live for the call and `info` outlives it.
            if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
                return None;
            }
            Some((
                info.volume_serial_number,
                info.file_index_high,
                info.file_index_low,
            ))
        }
        identity(dest_dir, relative).is_some()
            && identity(dest_dir, relative) == identity(staged_dir, staged)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (dest_dir, relative, staged_dir, staged);
        false
    }
}

/// True when `path` still names the file with `identity`. A parent moved
/// during publication keeps the file's identity but not its pathname.
pub(super) fn path_names_identity(path: &Path, identity: Option<(u64, u64)>) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        match identity {
            // symlink_metadata never follows the final component: a link
            // to the staged file reports the link's own identity and is
            // not a regular file, so it cannot pass as the published name.
            Some(identity) => std::fs::symlink_metadata(path).is_ok_and(|metadata| {
                metadata.file_type().is_file() && (metadata.dev(), metadata.ino()) == identity
            }),
            None => false,
        }
    }
    #[cfg(windows)]
    {
        let _ = identity;
        // No stable identity is exposed here, but a symlink occupant must
        // still never confirm: refuse reparse-point final components and
        // require a regular file entry to exist.
        std::fs::symlink_metadata(path)
            .is_ok_and(|metadata| metadata.is_file() && !metadata.file_type().is_symlink())
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (path, identity);
        true
    }
}

/// Outcome of a publication attempt. `NotDurable` means this call linked or
/// moved the file and the flush failed, so the name is visible but its
/// durability is unproven. A refused link or rename returns `Err`, so a caller
/// cannot attribute an occupant's bytes to this call.
#[derive(Debug)]
pub(super) enum Publish {
    Durable,
    NotDurable(std::io::Error),
}

/// Restore can rename in one step when the volume has no hard links.
///
/// The rename fallback is the only path without an atomic no-replace
/// guarantee: a writer that publishes between the occupancy check and the
/// rename can be displaced. Only a volume that cannot hard-link selects it, so
/// an unrelated link failure keeps the staged bytes instead of losing the
/// no-replace guarantee.
pub(super) fn publish_no_replace(
    from_dir: &Dir,
    from: &Path,
    to_dir: &Dir,
    to: &Path,
    keep_source: bool,
) -> std::io::Result<Publish> {
    #[cfg(test)]
    if FAIL_RESTORE_PUBLISH.swap(false, Ordering::SeqCst) {
        // Simulate a writer that publishes after the caller's pre-check, then
        // let the real publisher refuse the now occupied destination.
        to_dir
            .write(to, b"other writer")
            .expect("test hook publishes a sentinel");
    }
    let (parent_dir, file_name) = open_destination_parent(to_dir, to)?;
    match link_no_replace(from_dir, from, &parent_dir, &file_name) {
        Ok(()) => match finish_publication(from_dir, from, &parent_dir, &file_name, !keep_source) {
            Ok(()) => Ok(Publish::Durable),
            Err(cause) => Ok(Publish::NotDurable(cause)),
        },
        Err(cause) if cause.kind() == std::io::ErrorKind::Unsupported => {
            rename_fallback(from_dir, from, &parent_dir, &file_name)
        }
        // Any other link failure, including a permission denial that a
        // link-capable volume or a host policy can produce, is ambiguous. The
        // staged file and its recovery record stay, so a retry or a manual
        // restore keeps the bytes.
        Err(cause) => Err(cause),
    }
}

/// Move a staged file to its original name without replacing an occupant.
/// A successful rename is flushed before the caller can drop the recovery
/// record, so a crash cannot keep the record removal and lose the rename.
pub(super) fn rename_fallback(
    from_dir: &Dir,
    from: &Path,
    to_dir: &Dir,
    to: &Path,
) -> std::io::Result<Publish> {
    // Note: occupancy check then rename is racy against an unrelated
    // writer. It runs only when the volume cannot hard-link; a filesystem with
    // an atomic no-replace rename primitive would remove the race.
    #[cfg(test)]
    HARD_LINK_FALLBACK_USED.with(|flag| flag.set(true));
    stage_original(from_dir, from, to_dir, to)?;
    #[cfg(test)]
    if FAIL_RESTORE_SYNC.swap(false, Ordering::SeqCst) {
        return Ok(Publish::NotDurable(std::io::Error::other(
            "injected restore sync failure",
        )));
    }
    match sync_parent_entry(to_dir, to) {
        Ok(()) => Ok(Publish::Durable),
        Err(cause) => Ok(Publish::NotDurable(cause)),
    }
}
/// Probe the volume's hard-link support inside the verified quarantine
/// directory. Only an explicit "operation unsupported" answer proves that the
/// volume lacks the link operation. Linux exFAT reports `PermissionDenied`, but
/// a host policy can deny links on a link-capable volume with the same error,
/// so a denial stays ambiguous and the caller keeps the staged file instead of
/// publishing it through the non-atomic rename fallback.
pub(super) fn hard_link_supported(quarantine: &Dir) -> std::io::Result<bool> {
    let id = try_new_id()?;
    let first = PathBuf::from(format!("{id}.probe-a"));
    let second = PathBuf::from(format!("{id}.probe-b"));
    let file = create_new_file(quarantine, &first)?;
    drop(file);
    let supported = match quarantine.hard_link(&first, quarantine, &second) {
        Ok(()) => {
            let _ = quarantine.remove_file(&second);
            true
        }
        Err(cause) if cause.kind() == std::io::ErrorKind::Unsupported => false,
        Err(cause) => {
            let _ = quarantine.remove_file(&first);
            return Err(cause);
        }
    };
    let _ = quarantine.remove_file(&first);
    Ok(supported)
}

/// Prove that the actual file can be linked back after staging. A Linux
/// `protected_hardlinks` policy denies a link to a file the agent does not own,
/// and the staged inode keeps its owner. The volume probe uses a file the agent
/// created, so it cannot see that per-file denial. The probe link is created in
/// the file's own parent, which is also the directory restore links into, so a
/// denied add right there refuses the operation too. The probe stays inside
/// that parent: a root-level link would expose the inode to every account that
/// can read the write root, even when the file's own directory is private.
/// Reject the operation before the original moves instead of leaving bytes that
/// restore cannot return. An unsupported link operation stays allowed because
/// restore has the rename fallback for that case.
pub(super) fn restore_supported(root: &Dir, from: &Path) -> std::io::Result<()> {
    #[cfg(test)]
    if FAIL_RESTORE_PROBE.swap(false, Ordering::SeqCst) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "injected restore probe failure",
        ));
    }
    let parent = from
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let name = from.file_name().ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "restore probe needs a file name",
        )
    })?;
    let parent_dir = root.open_dir(parent)?;
    let probe = PathBuf::from(format!("{}.restore-probe", try_new_id()?));
    match parent_dir.hard_link(name, &parent_dir, &probe) {
        Ok(()) => parent_dir.remove_file(&probe).map_err(|cause| {
            // An untracked link would keep the document bytes reachable after
            // the restored file is deleted, so the original must not move.
            std::io::Error::new(
                cause.kind(),
                format!(
                    "cannot remove the restore probe {}: {cause}",
                    probe.display()
                ),
            )
        }),
        Err(cause) if cause.kind() == std::io::ErrorKind::Unsupported => Ok(()),
        Err(cause) => Err(cause),
    }
}

/// Check the write root before a confirmation is spent. Overwrite keeps this
/// early refusal for volumes without hard links. Restore can use a fallback on
/// those volumes: it checks the destination, then moves the staged file in one
/// rename without leaving an empty reservation behind.
/// `Ok(false)` means the volume genuinely lacks hard links. Every other
/// failure is a pre-stage problem, such as a file occupying the quarantine
/// path, and must not be reported as an unsupported volume.
pub(super) fn no_replace_supported(quarantine: &Dir) -> Result<bool, Value> {
    hard_link_supported(quarantine)
        .map_err(|cause| pre_consume_failed(format!("cannot probe hard-link support: {cause}")))
}
