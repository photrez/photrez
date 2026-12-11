use std::path::Path;

#[cfg(not(unix))]
use super::durability::create_new_file;
use cap_std::fs::{Dir, OpenOptions};

/// Copy the replaced file's DACL onto the replacement temp on Windows.
///
/// The temp is created in the quarantine directory, so without this it
/// inherits that directory's access instead of the target's. The DACL is set
/// protected: the copied entries already include everything the target
/// inherited, and parent inheritance must not add access the target denied.
#[cfg(windows)]
pub(super) mod replacement_dacl;

#[cfg(unix)]
use cap_std::fs::OpenOptionsExt;
/// Make a working directory private to the account running the agent.
///
/// The token and quarantine directories hold records the agent treats as its
/// own. If another principal can create or replace an entry there, the agent
/// cannot tell its record from a substituted one. Reject a write root or
/// working directory that another account owns, including a foreign write root
/// used by a privileged agent, then remove inherited access before any record
/// exists.
///
/// The write root is checked before `create` can add a directory, so a refused
/// root is left untouched. Returns the checked handle. Callers must use it for
/// every later record operation, so a second lookup of the name cannot resolve
/// another directory. The directory name is opened without following a symlink
/// in its final component, and the policy is applied through that same handle.
#[cfg(unix)]
pub(super) fn secure_private_dir(
    dir: &Dir,
    _root: &Path,
    name: &str,
    create: bool,
) -> std::io::Result<Dir> {
    use cap_std::fs::{MetadataExt, PermissionsExt};
    let agent = crate::unix_policy::effective_uid();
    if dir.open(Path::new("."))?.metadata()?.uid() != agent {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "write root is owned by another principal",
        ));
    }
    if create {
        let _created = crate::unix_policy::create_private_dir(dir, name)?;
    }
    let private = open_dir_nofollow(dir, name)?;
    let handle = private.open(Path::new("."))?;
    if handle.metadata()?.uid() != agent {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "working directory is owned by another principal",
        ));
    }
    crate::unix_policy::clear_access_acl(&handle)?;
    handle.set_permissions(cap_std::fs::Permissions::from_mode(0o700))?;
    Ok(private)
}

#[cfg(unix)]
pub(super) fn open_dir_nofollow(dir: &Dir, name: &str) -> std::io::Result<Dir> {
    use cap_std::fs::OpenOptionsExt;
    let mut options = OpenOptions::new();
    options
        .read(true)
        .custom_flags(crate::unix_policy::NO_FOLLOW | crate::unix_policy::DIRECTORY);
    let file = dir.open_with(name, &options)?.into_std();
    if !file.metadata()?.is_dir() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "working directory is not a plain directory",
        ));
    }
    Ok(Dir::from_std_file(file))
}

#[cfg(windows)]
pub(super) fn open_for_dacl(path: &Path) -> std::io::Result<std::fs::File> {
    use std::os::windows::fs::OpenOptionsExt;
    const READ_CONTROL: u32 = 0x0002_0000;
    const WRITE_DAC: u32 = 0x0004_0000;
    const FILE_SHARE_READ: u32 = 0x1;
    const FILE_SHARE_WRITE: u32 = 0x2;
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    std::fs::OpenOptions::new()
        .access_mode(READ_CONTROL | WRITE_DAC)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)
}

#[cfg(windows)]
pub(super) fn open_dir_nofollow(dir: &Dir, name: &str) -> std::io::Result<Dir> {
    use cap_std::fs::OpenOptionsExt;
    use std::os::windows::fs::MetadataExt;
    const FILE_SHARE_READ: u32 = 0x1;
    const FILE_SHARE_WRITE: u32 = 0x2;
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    let mut options = OpenOptions::new();
    options
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT);
    let file = dir.open_with(name, &options)?.into_std();
    let metadata = file.metadata()?;
    if !metadata.is_dir() || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "working directory is a reparse point or not a directory",
        ));
    }
    Ok(Dir::from_std_file(file))
}

#[cfg(windows)]
pub(super) fn secure_private_dir(
    dir: &Dir,
    root: &Path,
    name: &str,
    create: bool,
) -> std::io::Result<Dir> {
    let root_handle = dir.try_clone()?.into_std_file();
    // A foreign root must not gain a working directory it later refuses. Check
    // the root through its handle before creating anything.
    let mut just_created = false;
    if create {
        replacement_dacl::require_agent_owner(&root_handle)?;
        match dir.create_dir(name) {
            Ok(()) => just_created = true,
            Err(cause) if cause.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(cause) => return Err(cause),
        }
    }
    // Pin the entry through the capability handle first. cap-std opens
    // directories without delete sharing, so the name cannot be swapped before
    // the security handle resolves it.
    let private = open_dir_nofollow(dir, name)?;
    let target = open_for_dacl(&root.join(name))?;
    if just_created {
        // No staged entries can exist in a directory this call created, so
        // setting its DACL propagates nothing.
        replacement_dacl::restrict_to_owner(&target, &root_handle)?;
    } else if !replacement_dacl::is_owner_only_protected(&target, &root_handle)? {
        // An existing directory is verified, never re-secured: setting its
        // inheritable ACE would propagate to the staged originals inside
        // and rewrite their inherited ACEs, changing the access policy a
        // later restore publishes. Refuse instead.
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "existing working directory is not owner-only protected; refusing to change staged entries",
        ));
    }
    Ok(private)
}

#[cfg(not(any(unix, windows)))]
pub(super) fn secure_private_dir(
    _dir: &Dir,
    _root: &Path,
    _name: &str,
    _create: bool,
) -> std::io::Result<Dir> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "cannot verify a private working directory on this platform",
    ))
}

/// Create the replacement temp with owner-only access. The quarantine
/// directory can carry a default ACL that grants other users read access; the
/// target policy is applied from the staged file only after the copy, and it
/// must not widen access that existed while the temp was being written.
#[cfg(unix)]
pub(super) fn create_replacement_file(
    dir: &Dir,
    path: &Path,
) -> std::io::Result<cap_std::fs::File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true).mode(0o600);
    let file = dir.open_with(path, &options)?;
    // Remove the inherited entries through the descriptor while the file is
    // still empty. Mode bits only mask a named entry, they do not remove it.
    if let Err(cause) = crate::unix_policy::clear_access_acl(&file) {
        drop(file);
        let _ = dir.remove_file(path);
        return Err(cause);
    }
    Ok(file)
}

#[cfg(not(unix))]
pub(super) fn create_replacement_file(
    dir: &Dir,
    path: &Path,
) -> std::io::Result<cap_std::fs::File> {
    create_new_file(dir, path)
}

/// Read the replaced file's owner, mode, and access ACL through one handle.
///
/// Reading them through the retained directory handle keeps the values bound to
/// the file that staging later moves. A pathname lookup here could follow a
/// swap that the staging step never sees.
#[cfg(unix)]
pub(super) fn read_replacement_policy(
    dir: &Dir,
    relative: &Path,
) -> std::io::Result<(u32, u32, u32, Option<crate::unix_policy::AccessAcl>)> {
    use cap_std::fs::MetadataExt;
    // The ACL needs an open descriptor. A write-only or unreadable target has
    // no portable metadata-only open, so an overwrite of it is refused rather
    // than published with an unverified access policy. The open must not block
    // on a FIFO swapped in after validation; the regular-file check below runs
    // on the opened handle.
    let file = open_source_nonblocking(dir, relative)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "overwrite_file requires a regular file target",
        ));
    }
    let acl = crate::unix_policy::read_access_acl(&file)?;
    // The mode, owner, and ACL must come from one coherent state: a
    // writer with the file open can change the mode and remove the ACL
    // between reads, and combining the old mode with the new (absent)
    // ACL would widen access. Re-read the metadata and refuse when it
    // moved; the staged original stays recoverable by ID.
    let after = file.metadata()?;
    if (after.mode(), after.uid(), after.gid()) != (metadata.mode(), metadata.uid(), metadata.gid())
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "target policy changed while it was being read",
        ));
    }
    Ok((metadata.mode(), metadata.uid(), metadata.gid(), acl))
}

/// Apply the replaced file's owner, mode, and access ACL to the replacement.
///
/// A new file's group comes from the creating process or the parent directory,
/// so copying only the mode can hand the replacement to a different group. An
/// extended ACL can also make the group mode bits a mask rather than the
/// owning group's access; without it those bits would grant that group more.
/// The owner change clears the set-user-ID and set-group-ID bits, so the mode
/// is applied again afterwards. Every change goes through the replacement's
/// descriptor, and a failure refuses the write before any replacement bytes
/// exist.
#[cfg(unix)]
pub(super) fn preserve_replacement_policy(
    file: &cap_std::fs::File,
    mode: u32,
    uid: u32,
    gid: u32,
    acl: Option<&crate::unix_policy::AccessAcl>,
) -> std::io::Result<()> {
    use cap_std::fs::{MetadataExt, PermissionsExt};
    use std::os::fd::AsRawFd;
    let current = file.metadata()?;
    if (current.uid(), current.gid()) != (uid, gid) {
        crate::unix_policy::apply_owner(file.as_raw_fd(), uid, gid)?;
    }
    // Set-user-ID/set-group-ID bits belong to the original executable,
    // not to these replacement bytes, so they never carry over.
    let mode = mode & 0o777;
    match acl {
        Some(acl) => {
            file.set_permissions(cap_std::fs::Permissions::from_mode(mode))?;
            crate::unix_policy::apply_access_acl(file, acl)?;
        }
        None => {
            // A target without an ACL still needs enforcement: the temp may
            // inherit a default ACL from the quarantine directory, and mode
            // bits only change its mask, not its named entries.
            crate::unix_policy::clear_access_acl(file)?;
            file.set_permissions(cap_std::fs::Permissions::from_mode(mode))?;
        }
    }
    Ok(())
}

/// Open a source without waiting for a writer. On Unix a pipe swapped in
/// after validation would otherwise block `open` until a writer appears.
pub(super) fn open_source_nonblocking(
    dir: &Dir,
    relative: &Path,
) -> std::io::Result<cap_std::fs::File> {
    let mut options = OpenOptions::new();
    options.read(true);
    // ponytail: cap-std hides `nonblock` behind its cap-fs-ext shim. The
    // inherent setter avoids adding a dependency for one flag.
    options._cap_fs_ext_nonblock(true);
    dir.open_with(relative, &options)
}
