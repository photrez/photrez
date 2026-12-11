use std::path::{Path, PathBuf};

#[cfg(unix)]
use cap_std::ambient_authority;
use cap_std::fs::{Dir, OpenOptions};

#[cfg(test)]
use super::faults::*;
#[cfg(windows)]
use super::platform::{open_for_dacl, replacement_dacl};
#[cfg(test)]
#[cfg(test)]
use std::sync::atomic::Ordering;
/// Open a directory as a handle that `sync_all` accepts. The open itself
/// enforces the entry type, so a substituted file or FIFO is refused instead
/// of being opened and waited on. cap-std opens directories with `O_PATH` on
/// Linux, and `fsync` on that descriptor fails with `EBADF`, so reopen the
/// directory through the handle before syncing.
#[cfg(unix)]
pub(super) fn open_directory_for_sync(path: &Path) -> std::io::Result<std::fs::File> {
    let dir = Dir::open_ambient_dir(path, ambient_authority())?;
    dir.open(Path::new(".")).map(|file| file.into_std())
}

/// Make a directory entry durable. The path comes from this process's own
/// canonical write root, never from caller text.
#[cfg(unix)]
pub(super) fn sync_directory(path: &Path) -> std::io::Result<()> {
    open_directory_for_sync(path)?.sync_all()
}

/// Flush the two directory entries a completed stage changes. The rename has
/// already happened, so a failure is reported with the id the caller needs.
pub(super) fn sync_staged_directories(
    source_parent: &Path,
    quarantine: &Path,
) -> std::io::Result<()> {
    #[cfg(test)]
    if FAIL_STAGE_SYNC.swap(false, Ordering::SeqCst) {
        return Err(std::io::Error::other("injected stage sync failure"));
    }
    #[cfg(unix)]
    {
        sync_directory(source_parent)?;
        sync_directory(quarantine)
    }
    #[cfg(not(unix))]
    {
        let _ = (source_parent, quarantine);
        Ok(())
    }
}

/// Make the directory entry for `relative` durable through the retained root
/// handle, so a rename cannot redirect the flush between the check and the
/// sync.
#[cfg(unix)]
pub(super) fn sync_parent_entry(dir: &Dir, relative: &Path) -> std::io::Result<()> {
    let parent = relative
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let parent_dir = dir.open_dir(parent)?;
    // Reopen through the handle: cap-std directory handles are `O_PATH` on
    // Linux, and `fsync` on that descriptor returns `EBADF`.
    parent_dir.open(Path::new("."))?.into_std().sync_all()
}

#[cfg(not(unix))]
pub(super) fn sync_parent_entry(_dir: &Dir, _relative: &Path) -> std::io::Result<()> {
    Ok(())
}

/// Flush the directory behind one already-open handle. The restore retry
/// uses this instead of reopening the parent by pathname, so a parent
/// renamed during the check cannot redirect the flush to a different
/// directory than the one that was identity-checked.
#[cfg(unix)]
pub(super) fn sync_dir_handle(dir: &Dir) -> std::io::Result<()> {
    dir.open(Path::new("."))?.into_std().sync_all()
}

#[cfg(not(unix))]
pub(super) fn sync_dir_handle(_dir: &Dir) -> std::io::Result<()> {
    Ok(())
}

/// Recreate the parent chain for a restore and flush each new directory's own
/// entry in its parent. Flushing a directory does not make that directory's
/// entry durable in its parent, so a crash could lose a recreated ancestor
/// after the staged copy is removed. An existing component is left alone.
///
/// A recreated parent starts owner-only: the file being restored may have
/// been private only because its parent was, and a default-mode parent
/// would publish it to every account that can reach the root.
pub(super) fn create_durable_parents(
    root: &Dir,
    _root_path: &Path,
    relative: &Path,
) -> std::io::Result<()> {
    let Some(parent) = relative
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    else {
        return Ok(());
    };
    #[cfg(windows)]
    let root_handle = root.try_clone()?.into_std_file();
    #[cfg(unix)]
    let mut handle = root.try_clone()?;
    let mut current = PathBuf::new();
    for component in parent.components() {
        current.push(component);
        #[cfg(unix)]
        {
            let std::path::Component::Normal(name) = component else {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "restore parent components must be plain names",
                ));
            };
            let name = name.to_str().ok_or_else(|| {
                std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "restore parent name is not valid Unicode",
                )
            })?;
            // create_private_dir distinguishes a fresh directory from an
            // existing entry. Only a fresh one gets its inherited ACL
            // cleared; an existing component is left alone apart from the
            // durability flush, which a retry may still owe from the
            // attempt that created it.
            let created = crate::unix_policy::create_private_dir(&handle, name)?;
            if !root.symlink_metadata(&current)?.file_type().is_dir() {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::AlreadyExists,
                    format!("{} is not a directory", current.display()),
                ));
            }
            if created {
                // A default ACL on the parent copies to the new entry
                // and outranks the 0700 mode on macOS, so clear any
                // inherited access before the directory is used.
                let fresh = handle.open(name)?;
                crate::unix_policy::clear_access_acl(&fresh)?;
            }
            durable_new_directory(root, &current)?;
            handle = handle.open_dir(name)?;
            continue;
        }
        #[cfg(not(unix))]
        match root.create_dir(&current) {
            Ok(()) => {
                #[cfg(windows)]
                {
                    // Pin the new entry through the capability handle first,
                    // then restrict it through a WRITE_DAC handle by path,
                    // mirroring secure_private_dir.
                    let _pinned = root.open_dir(&current)?;
                    let dir_handle = open_for_dacl(&_root_path.join(&current))?;
                    replacement_dacl::restrict_to_owner(&dir_handle, &root_handle)?;
                }
                durable_new_directory(root, &current)?;
            }
            Err(cause) if cause.kind() == std::io::ErrorKind::AlreadyExists => {
                if !root.symlink_metadata(&current)?.file_type().is_dir() {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::AlreadyExists,
                        format!("{} is not a directory", current.display()),
                    ));
                }
            }
            Err(cause) => return Err(cause),
        }
    }
    Ok(())
}

#[cfg(unix)]
pub(super) fn durable_new_directory(root: &Dir, path: &Path) -> std::io::Result<()> {
    sync_parent_entry(root, path)
}

#[cfg(not(unix))]
pub(super) fn durable_new_directory(_root: &Dir, _path: &Path) -> std::io::Result<()> {
    Ok(())
}

/// Create a file exclusively under `dir`. A second call at the same path fails
/// instead of replacing a file another writer published there.
pub(super) fn create_new_file(dir: &Dir, path: &Path) -> std::io::Result<cap_std::fs::File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    dir.open_with(path, &options)
}
