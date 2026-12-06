#![allow(unsafe_code)] // SAFETY: descriptor-only FFI; every buffer is owned here and no pointer outlives its call.

//! Preserve a replaced file's access policy on the replacement itself.
//!
//! The replacement is a new inode, so its owner, mode, and extended access ACL
//! must be copied from the file it replaces. Ownership and mode are applied
//! through the replacement's own descriptor: a pathname lookup after the open
//! could name a different file.

use std::io;
use std::os::fd::RawFd;

/// Test hook that replaces the process uid, so a uid mismatch can be exercised
/// without running the suite as root.
#[cfg(test)]
pub(super) static FORCED_UID: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Effective user id of this process. A private working directory must belong
/// to the account that is actually running the agent, not merely to the owner
/// of the configured write root: a privileged agent must not adopt a foreign
/// root by changing its permissions.
pub(super) fn effective_uid() -> u32 {
    #[cfg(test)]
    {
        let forced = FORCED_UID.load(std::sync::atomic::Ordering::SeqCst);
        if forced != 0 {
            return forced;
        }
    }
    unsafe extern "C" {
        fn geteuid() -> u32;
    }
    // SAFETY: `geteuid` takes no arguments and only reads process state.
    unsafe { geteuid() }
}

/// Create a directory with mode `0700`, which prevents umask-based access at
/// creation. On macOS, inherited ACL entries from the parent are not suppressed
/// by the mode, so callers must remove them with `clear_access_acl` before any
/// record is written.
///
/// Returns whether this call created the directory (`true`) or the name was
/// already taken (`false`). mkdirat reports an occupied name as EEXIST on
/// Linux and ENOTDIR on macOS when the occupant is not a directory; both
/// count as existing here, and callers verify the entry is a directory.
pub(super) fn create_private_dir(dir: &cap_std::fs::Dir, name: &str) -> io::Result<bool> {
    use std::ffi::CString;
    use std::os::fd::AsRawFd;
    unsafe extern "C" {
        fn mkdirat(dirfd: i32, path: *const std::ffi::c_char, mode: u32) -> i32;
    }
    let name = CString::new(name).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "working directory name is not a C string",
        )
    })?;
    // SAFETY: the descriptor is open for the call and `name` is a live C string.
    let created = unsafe { mkdirat(dir.as_raw_fd(), name.as_ptr(), 0o700) };
    if created == 0 {
        return Ok(true);
    }
    let error = io::Error::last_os_error();
    if matches!(
        error.kind(),
        io::ErrorKind::AlreadyExists | io::ErrorKind::NotADirectory
    ) {
        Ok(false)
    } else {
        Err(error)
    }
}

/// Plant a FIFO through a directory handle. Test-only, so a non-directory open
/// can be exercised without a shell.
#[cfg(test)]
pub(super) fn create_fifo(dir: &cap_std::fs::Dir, name: &str) -> io::Result<()> {
    use std::ffi::CString;
    use std::os::fd::AsRawFd;
    unsafe extern "C" {
        fn mkfifoat(dirfd: i32, path: *const std::ffi::c_char, mode: u32) -> i32;
    }
    let name = CString::new(name)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "fifo name is not a C string"))?;
    // SAFETY: the descriptor is open for the call and `name` is a live C string.
    if unsafe { mkfifoat(dir.as_raw_fd(), name.as_ptr(), 0o600) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

// Linux open flags are per architecture, not merely per operating system.
// AArch64, 32-bit ARM, M68K, PowerPC, and PowerPC64 use `O_DIRECTORY = 0o40000`
// and `O_NOFOLLOW = 0o100000`; the generic table, which includes x86-64,
// RISC-V, S390X, and LoongArch64, uses `0o200000` and `0o400000`. MIPS and
// SPARC also move `O_NONBLOCK`. These values match `linux-raw-sys`, the table
// `rustix` and `cap-std` open with, so the flags mean the same on every target
// this file lists.
#[cfg(target_os = "linux")]
const OLD_DIRECTORY_LAYOUT: bool = cfg!(any(
    target_arch = "aarch64",
    target_arch = "arm",
    target_arch = "m68k",
    target_arch = "powerpc",
    target_arch = "powerpc64"
));

/// Open flag that refuses a symlink in the final path component.
#[cfg(target_os = "linux")]
pub(super) const NO_FOLLOW: i32 = if OLD_DIRECTORY_LAYOUT {
    0o100000
} else {
    0o400000
};
#[cfg(target_os = "macos")]
pub(super) const NO_FOLLOW: i32 = 0x0100;
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub(super) const NO_FOLLOW: i32 = 0;

/// Open flag that fails unless the entry is a directory. Without it, a planted
/// FIFO opens for reading and blocks until a writer appears.
#[cfg(target_os = "linux")]
pub(super) const DIRECTORY: i32 = if OLD_DIRECTORY_LAYOUT {
    0o40000
} else {
    0o200000
};
#[cfg(target_os = "macos")]
pub(super) const DIRECTORY: i32 = 0x10_0000;
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub(super) const DIRECTORY: i32 = 0;

/// Open flag that returns instead of waiting for a FIFO writer. A regular file
/// ignores it, so a record open cannot stall on a planted pipe.
#[cfg(target_os = "linux")]
pub(super) const NONBLOCK: i32 = if cfg!(any(
    target_arch = "mips",
    target_arch = "mips32r6",
    target_arch = "mips64",
    target_arch = "mips64r6"
)) {
    0o200
} else if cfg!(any(target_arch = "sparc", target_arch = "sparc64")) {
    0o40000
} else {
    0o4000
};
#[cfg(target_os = "macos")]
pub(super) const NONBLOCK: i32 = 0x0004;
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub(super) const NONBLOCK: i32 = 0;

/// The replaced file's access ACL in the platform's own representation.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) use imp::{AccessAcl, apply_access_acl, clear_access_acl, read_access_acl};

/// No portable ACL handle exists on this Unix target, so a policy check cannot
/// prove that the ACL is preserved.
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub(super) struct AccessAcl;

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub(super) fn read_access_acl(_file: &cap_std::fs::File) -> io::Result<Option<AccessAcl>> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "cannot verify access ACL preservation on this platform",
    ))
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub(super) fn apply_access_acl(_file: &cap_std::fs::File, _acl: &AccessAcl) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "cannot verify access ACL preservation on this platform",
    ))
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub(super) fn clear_access_acl(_file: &cap_std::fs::File) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "cannot verify access ACL preservation on this platform",
    ))
}

/// Change the owner and group through the descriptor.
pub(super) fn apply_owner(fd: RawFd, uid: u32, gid: u32) -> io::Result<()> {
    // POSIX `fchown`: uid_t and gid_t are 32-bit on every supported Unix target.
    unsafe extern "C" {
        fn fchown(fd: i32, owner: u32, group: u32) -> i32;
    }
    // SAFETY: fchown only reads the descriptor and the two scalar arguments.
    if unsafe { fchown(fd, uid, gid) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(target_os = "linux")]
mod imp {
    use std::io;
    use std::os::fd::{AsRawFd, RawFd};
    use std::ptr;

    // Linux errno values are per ABI. SPARC uses ENODATA 111, MIPS uses
    // EOPNOTSUPP 122, and SPARC also uses EOPNOTSUPP 45. Values follow
    // `linux-raw-sys` 0.12.1, the table `rustix` and `cap-std` use.
    const ENODATA: i32 = if cfg!(any(target_arch = "sparc", target_arch = "sparc64")) {
        111
    } else {
        61
    };
    const EOPNOTSUPP: i32 = if cfg!(any(
        target_arch = "mips",
        target_arch = "mips32r6",
        target_arch = "mips64",
        target_arch = "mips64r6"
    )) {
        122
    } else if cfg!(any(target_arch = "sparc", target_arch = "sparc64")) {
        45
    } else {
        95
    };
    const ACL_NAME: &[u8] = b"system.posix_acl_access\0";
    const NFS4_ACL_NAME: &[u8] = b"system.nfs4_acl\0";

    unsafe extern "C" {
        fn fgetxattr(fd: i32, name: *const u8, value: *mut u8, size: usize) -> isize;
        fn fsetxattr(fd: i32, name: *const u8, value: *const u8, size: usize, flags: i32) -> i32;
        fn fremovexattr(fd: i32, name: *const u8) -> i32;
    }

    /// The `system.posix_acl_access` blob. The kernel owns its format, so it is
    /// copied verbatim instead of being decoded.
    pub(crate) struct AccessAcl(Vec<u8>);

    impl AccessAcl {
        #[cfg(test)]
        pub(crate) fn bytes(&self) -> &[u8] {
            &self.0
        }
    }

    pub(crate) fn read_access_acl(file: &cap_std::fs::File) -> io::Result<Option<AccessAcl>> {
        let fd: RawFd = file.as_raw_fd();
        let mut size = query(fd)?;
        if size == 0 {
            return Ok(None);
        }
        // The ACL can change between the size query and the read. Grow the
        // buffer and retry while the kernel reports that it did not fit.
        for _ in 0..4 {
            let mut bytes = vec![0_u8; size];
            // SAFETY: the buffer is owned and `size` bytes long; fgetxattr only writes into it.
            let read = unsafe { fgetxattr(fd, ACL_NAME.as_ptr(), bytes.as_mut_ptr(), bytes.len()) };
            if read >= 0 {
                bytes.truncate(read as usize);
                return Ok(Some(AccessAcl(bytes)));
            }
            let error = io::Error::last_os_error();
            if error.raw_os_error() == Some(ERANGE) {
                size = query(fd)?;
                if size == 0 {
                    return Ok(None);
                }
                continue;
            }
            return Err(error);
        }
        Err(io::Error::other("access ACL changed while it was read"))
    }

    fn query(fd: RawFd) -> io::Result<usize> {
        // SAFETY: a null value with size 0 asks for the length only.
        let size = unsafe { fgetxattr(fd, ACL_NAME.as_ptr(), ptr::null_mut(), 0) };
        if size >= 0 {
            return Ok(size as usize);
        }
        let error = io::Error::last_os_error();
        match error.raw_os_error() {
            // No ACL means there is no wider access policy to lose.
            Some(ENODATA) => Ok(0),
            // A filesystem that cannot store POSIX ACLs may still carry the
            // real policy as an NFSv4 ACL (Linux NFSv4 mounts answer
            // EOPNOTSUPP for system.posix_acl_access). Treating that as "no
            // ACL" would publish the replacement without the target's
            // named grants, so refuse when an NFSv4 ACL is present.
            Some(EOPNOTSUPP) => {
                if has_nfs4_acl(fd)? {
                    Err(io::Error::new(
                        io::ErrorKind::Unsupported,
                        "target carries an NFSv4 ACL that overwrite cannot reproduce",
                    ))
                } else {
                    Ok(0)
                }
            }
            _ => Err(error),
        }
    }

    fn has_nfs4_acl(fd: RawFd) -> io::Result<bool> {
        // SAFETY: a null value with size 0 asks for the length only.
        let size = unsafe { fgetxattr(fd, NFS4_ACL_NAME.as_ptr(), ptr::null_mut(), 0) };
        if size > 0 {
            return Ok(true);
        }
        if size == 0 {
            return Ok(false);
        }
        let error = io::Error::last_os_error();
        match error.raw_os_error() {
            Some(ENODATA) | Some(EOPNOTSUPP) => Ok(false),
            _ => Err(error),
        }
    }

    pub(crate) fn apply_access_acl(file: &cap_std::fs::File, acl: &AccessAcl) -> io::Result<()> {
        // SAFETY: the blob is owned by `acl` and lives for the call.
        let written = unsafe {
            fsetxattr(
                file.as_raw_fd(),
                ACL_NAME.as_ptr(),
                acl.0.as_ptr(),
                acl.0.len(),
                0,
            )
        };
        if written == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }

    /// Remove a POSIX access ACL inherited from the creating directory.
    /// Refuses when an NFSv4 ACL remains afterwards: POSIX cleanup cannot
    /// remove those grants, and reporting success while they persist
    /// would leave the directory writable by their principals. Callers
    /// (working-directory securing, restore parents, replacement temps)
    /// must fail closed instead.
    pub(crate) fn clear_access_acl(file: &cap_std::fs::File) -> io::Result<()> {
        // SAFETY: the name is a static NUL-terminated string.
        let removed = unsafe { fremovexattr(file.as_raw_fd(), ACL_NAME.as_ptr()) };
        if removed != 0 {
            let error = io::Error::last_os_error();
            match error.raw_os_error() {
                Some(ENODATA) | Some(EOPNOTSUPP) => {}
                _ => return Err(error),
            }
        }
        if has_nfs4_acl(file.as_raw_fd())? {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "directory still carries an NFSv4 ACL that cannot be removed",
            ));
        }
        Ok(())
    }

    // ERANGE is the same value on every Linux ABI with a verified xattr call.
    const ERANGE: i32 = 34;
}

#[cfg(target_os = "macos")]
mod imp {
    use std::ffi::c_void;
    use std::io;
    use std::os::fd::AsRawFd;

    type Acl = *mut c_void;
    type Filesec = *mut c_void;
    // xnu sys/acl.h: ACL_TYPE_EXTENDED and the errno values acl_get_fd_np uses
    // when the file has no ACL or its filesystem cannot store one.
    const ACL_TYPE_EXTENDED: i32 = 0x100;
    // xnu sys/fcntl.h: FILESEC_ACL, and the removal sentinel that
    // vfs_syscalls.c treats as an explicit remove request.
    const FILESEC_ACL: i32 = 5;
    // `core::ffi::c_void` has alignment 1, so the dangling value is the
    // sentinel `(void *)1` without an integer-to-pointer cast.
    const FILESEC_REMOVE_ACL: *const c_void = std::ptr::dangling::<c_void>();
    const ENOENT: i32 = 2;
    const ENOTSUP: i32 = 45;

    unsafe extern "C" {
        fn acl_get_fd_np(fd: i32, kind: i32) -> Acl;
        fn acl_set_fd_np(fd: i32, acl: Acl, kind: i32) -> i32;
        fn acl_free(object: *mut c_void) -> i32;
        fn filesec_init() -> Filesec;
        fn filesec_free(filesec: Filesec);
        fn filesec_set_property(filesec: Filesec, property: i32, value: *const c_void) -> i32;
        fn fchmodx_np(fd: i32, filesec: Filesec) -> i32;
    }

    pub(crate) struct AccessAcl(Acl);

    impl Drop for AccessAcl {
        fn drop(&mut self) {
            // SAFETY: the handle came from acl_get_fd_np and is freed once.
            unsafe {
                acl_free(self.0);
            }
        }
    }

    pub(crate) fn read_access_acl(file: &cap_std::fs::File) -> io::Result<Option<AccessAcl>> {
        // SAFETY: acl_get_fd_np only reads the descriptor and returns a new ACL handle.
        let acl = unsafe { acl_get_fd_np(file.as_raw_fd(), ACL_TYPE_EXTENDED) };
        if !acl.is_null() {
            return Ok(Some(AccessAcl(acl)));
        }
        let error = io::Error::last_os_error();
        match error.raw_os_error() {
            Some(ENOENT) | Some(ENOTSUP) => Ok(None),
            _ => Err(error),
        }
    }

    pub(crate) fn apply_access_acl(file: &cap_std::fs::File, acl: &AccessAcl) -> io::Result<()> {
        // SAFETY: the ACL handle is owned by `acl` and stays alive for the call.
        if unsafe { acl_set_fd_np(file.as_raw_fd(), acl.0, ACL_TYPE_EXTENDED) } == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }

    /// Remove a file ACL inherited from the creating directory. macOS has no
    /// descriptor-based delete (`acl_delete_fd_np` returns ENOTSUP), so set
    /// the filesec removal sentinel and apply it; the kernel then removes the
    /// extended ACL instead of replacing it.
    pub(crate) fn clear_access_acl(file: &cap_std::fs::File) -> io::Result<()> {
        if read_access_acl(file)?.is_none() {
            return Ok(());
        }
        // SAFETY: filesec_init returns an owned filesec, freed exactly once below.
        let filesec = unsafe { filesec_init() };
        if filesec.is_null() {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: the sentinel is copied into the filesec, never dereferenced.
        let set = unsafe { filesec_set_property(filesec, FILESEC_ACL, FILESEC_REMOVE_ACL) };
        // SAFETY: the descriptor and the owned filesec stay alive for the call.
        let written = if set == 0 {
            unsafe { fchmodx_np(file.as_raw_fd(), filesec) }
        } else {
            -1
        };
        let error = io::Error::last_os_error();
        // SAFETY: this function owns the filesec and frees it exactly once.
        unsafe {
            filesec_free(filesec);
        }
        if written == 0 {
            return Ok(());
        }
        match error.raw_os_error() {
            // No ACL, or a filesystem that cannot store one, means nothing is
            // inherited to remove.
            Some(ENOENT) | Some(ENOTSUP) => Ok(()),
            _ => Err(error),
        }
    }
}
