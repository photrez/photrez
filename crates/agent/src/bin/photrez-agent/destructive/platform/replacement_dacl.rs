#![allow(unsafe_code)]
// SAFETY: only named-object DACL calls; every buffer is owned here and the
// descriptor is freed before the call returns.

use std::ffi::{OsStr, c_void};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::AsRawHandle;
use std::path::Path;
use std::ptr;

pub(super) type Sid = *mut c_void;

pub(super) const ERROR_SUCCESS: u32 = 0;
pub(super) const SE_FILE_OBJECT: u32 = 1;
pub(super) const OWNER_SECURITY_INFORMATION: u32 = 0x0000_0001;
pub(super) const DACL_SECURITY_INFORMATION: u32 = 0x0004;
pub(super) const LABEL_SECURITY_INFORMATION: u32 = 0x10;
pub(super) const PROTECTED_DACL_SECURITY_INFORMATION: u32 = 0x8000_0000;
pub(super) const TOKEN_QUERY: u32 = 0x0008;
// `TokenOwner` and `TokenUser` information classes.
pub(super) const TOKEN_OWNER_CLASS: u32 = 4;
pub(super) const TOKEN_USER_CLASS: u32 = 1;
pub(super) const ACL_REVISION: u32 = 2;
// `OBJECT_INHERIT_ACE | CONTAINER_INHERIT_ACE`: entries created below the
// directory inherit the same owner-only grant.
pub(super) const OWNER_ONLY_INHERIT: u32 = 0x3;
pub(super) const GENERIC_ALL: u32 = 0x1000_0000;
// One access-allowed ACE plus the ACL header fits well inside this buffer.
pub(super) const ACL_STORAGE_WORDS: usize = 128;
// `SE_DACL_PROTECTED` bit of `SECURITY_DESCRIPTOR.Control`.
pub(super) const SE_DACL_PROTECTED: u16 = 0x1000;
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
const REPARSE_TAG_NAME_SURROGATE: u32 = 0x2000_0000;
const FILE_ATTRIBUTE_TAG_INFO_CLASS: i32 = 9;

#[repr(C)]
#[derive(Default)]
struct FileAttributeTagInfo {
    file_attributes: u32,
    reparse_tag: u32,
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn LocalFree(memory: *mut c_void) -> *mut c_void;
    fn GetCurrentProcess() -> *mut c_void;
    fn CloseHandle(handle: *mut c_void) -> i32;
    fn GetFileInformationByHandleEx(
        file: *mut c_void,
        information_class: i32,
        information: *mut c_void,
        buffer_size: u32,
    ) -> i32;
}

#[link(name = "advapi32")]
unsafe extern "system" {
    fn OpenProcessToken(process: *mut c_void, desired_access: u32, token: *mut *mut c_void) -> i32;
    fn GetTokenInformation(
        token: *mut c_void,
        info_class: u32,
        info: *mut c_void,
        length: u32,
        returned: *mut u32,
    ) -> i32;
    fn GetLengthSid(sid: Sid) -> u32;
    fn CopySid(length: u32, destination: *mut c_void, source: Sid) -> i32;
    fn GetNamedSecurityInfoW(
        name: *mut u16,
        object_type: u32,
        security_info: u32,
        owner: *mut Sid,
        group: *mut Sid,
        dacl: *mut *mut c_void,
        sacl: *mut *mut c_void,
        descriptor: *mut *mut c_void,
    ) -> u32;
    #[cfg(test)]
    fn SetNamedSecurityInfoW(
        name: *mut u16,
        object_type: u32,
        security_info: u32,
        owner: Sid,
        group: Sid,
        dacl: *const c_void,
        sacl: *const c_void,
    ) -> u32;
    #[cfg(test)]
    fn ConvertStringSidToSidW(value: *const u16, sid: *mut Sid) -> i32;
    fn GetSecurityDescriptorSacl(
        security_descriptor: *const c_void,
        present: *mut i32,
        sacl: *mut *mut c_void,
        defaulted: *mut i32,
    ) -> i32;
    #[cfg(test)]
    fn LookupPrivilegeValueW(system: *const u16, name: *const u16, luid: *mut u64) -> i32;
    #[cfg(test)]
    fn AdjustTokenPrivileges(
        token: *mut c_void,
        disable_all: i32,
        new_state: *const c_void,
        buffer_length: u32,
        previous_state: *mut c_void,
        return_length: *mut u32,
    ) -> i32;
    fn InitializeAcl(acl: *mut c_void, length: u32, revision: u32) -> i32;
    fn AddAccessAllowedAceEx(
        acl: *mut c_void,
        revision: u32,
        ace_flags: u32,
        access_mask: u32,
        sid: Sid,
    ) -> i32;
    fn EqualSid(a: Sid, b: Sid) -> i32;
    fn GetSecurityInfo(
        handle: *mut c_void,
        object_type: u32,
        security_info: u32,
        owner: *mut Sid,
        group: *mut Sid,
        dacl: *mut *mut c_void,
        sacl: *mut *mut c_void,
        descriptor: *mut *mut c_void,
    ) -> u32;
    fn SetSecurityInfo(
        handle: *mut c_void,
        object_type: u32,
        security_info: u32,
        owner: Sid,
        group: Sid,
        dacl: *const c_void,
        sacl: *const c_void,
    ) -> u32;
}

pub(super) fn wide(path: &Path) -> Vec<u16> {
    OsStr::new(path.as_os_str())
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

/// The descriptor owns the DACL, so it must outlive every use of `dacl`.
pub(super) struct Descriptor(*mut c_void);

impl Drop for Descriptor {
    fn drop(&mut self) {
        unsafe { LocalFree(self.0) };
    }
}

pub(super) fn error(code: u32) -> std::io::Error {
    std::io::Error::from_raw_os_error(code as i32)
}

/// Read `path`'s DACL into a descriptor that must stay alive while the
/// returned pointer is used. Test-only: production reads go through
/// `read_handle_dacl` on an already-open file.
#[cfg(test)]
pub(super) fn read_dacl(path: &Path) -> std::io::Result<(Descriptor, *mut c_void)> {
    let mut name = wide(path);
    let mut dacl: *mut c_void = ptr::null_mut();
    let mut descriptor: *mut c_void = ptr::null_mut();
    let status = unsafe {
        GetNamedSecurityInfoW(
            name.as_mut_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            ptr::null_mut(),
            ptr::null_mut(),
            &mut dacl,
            ptr::null_mut(),
            &mut descriptor,
        )
    };
    if status != ERROR_SUCCESS {
        return Err(error(status));
    }
    Ok((Descriptor(descriptor), dacl))
}

/// Read `path`'s mandatory integrity label ACL into a descriptor that
/// must stay alive while the returned pointer is used. The label is
/// the SACL of the returned descriptor: the ppSacl slot itself is
/// only filled for SACL_SECURITY_INFORMATION, which needs a
/// privilege the agent does not hold. Test-only: production reads go
/// through `read_handle_label`.
#[cfg(test)]
pub(super) fn read_label(path: &Path) -> std::io::Result<(Descriptor, *mut c_void)> {
    let mut name = wide(path);
    let mut descriptor: *mut c_void = ptr::null_mut();
    let status = unsafe {
        GetNamedSecurityInfoW(
            name.as_mut_ptr(),
            SE_FILE_OBJECT,
            LABEL_SECURITY_INFORMATION,
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
            &mut descriptor,
        )
    };
    if status != ERROR_SUCCESS {
        return Err(error(status));
    }
    let mut present: i32 = 0;
    let mut sacl: *mut c_void = ptr::null_mut();
    let mut defaulted: i32 = 0;
    if unsafe { GetSecurityDescriptorSacl(descriptor, &mut present, &mut sacl, &mut defaulted) }
        == 0
    {
        return Err(std::io::Error::last_os_error());
    }
    let label = if present != 0 && !sacl.is_null() {
        sacl
    } else {
        ptr::null_mut()
    };
    Ok((Descriptor(descriptor), label))
}

#[cfg(test)]
pub(super) fn write_dacl(
    path: &Path,
    dacl: *const c_void,
    label: Option<*mut c_void>,
) -> std::io::Result<()> {
    let mut name = wide(path);
    let mut security_info = DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION;
    if label.is_some() {
        security_info |= LABEL_SECURITY_INFORMATION;
    }
    let status = unsafe {
        SetNamedSecurityInfoW(
            name.as_mut_ptr(),
            SE_FILE_OBJECT,
            security_info,
            ptr::null_mut(),
            ptr::null_mut(),
            dacl,
            label.unwrap_or(ptr::null_mut()),
        )
    };
    if status == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(error(status))
    }
}

/// Apply DACL and optional mandatory label directly to an open handle with `WRITE_DAC`.
pub(super) fn write_dacl_to_handle(
    target: &std::fs::File,
    dacl: *const c_void,
    label: Option<*mut c_void>,
) -> std::io::Result<()> {
    let mut security_info = DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION;
    if label.is_some() {
        security_info |= LABEL_SECURITY_INFORMATION;
    }
    let status = unsafe {
        SetSecurityInfo(
            target.as_raw_handle().cast::<c_void>(),
            SE_FILE_OBJECT,
            security_info,
            ptr::null_mut(),
            ptr::null_mut(),
            dacl,
            label.unwrap_or(ptr::null_mut()),
        )
    };
    if status == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(error(status))
    }
}

/// Returns true only for name-surrogate reparse points (symlinks/junctions), allowing CompactOS/OneDrive.
pub(crate) fn is_name_surrogate_reparse_point(file: &std::fs::File) -> std::io::Result<bool> {
    let mut info = FileAttributeTagInfo::default();
    let ok = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle().cast::<c_void>(),
            FILE_ATTRIBUTE_TAG_INFO_CLASS,
            (&mut info as *mut FileAttributeTagInfo).cast::<c_void>(),
            std::mem::size_of::<FileAttributeTagInfo>() as u32,
        )
    };
    if ok == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(info.file_attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
        && info.reparse_tag & REPARSE_TAG_NAME_SURROGATE != 0)
}

/// Read only `handle`'s owner SID. The descriptor keeps the SID alive.
pub(super) fn read_handle_owner(
    handle: *mut c_void,
    object_type: u32,
) -> std::io::Result<(Descriptor, Sid)> {
    let mut owner: Sid = ptr::null_mut();
    let mut descriptor: *mut c_void = ptr::null_mut();
    let status = unsafe {
        GetSecurityInfo(
            handle,
            object_type,
            OWNER_SECURITY_INFORMATION,
            &mut owner,
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
            &mut descriptor,
        )
    };
    if status != ERROR_SUCCESS {
        return Err(error(status));
    }
    Ok((Descriptor(descriptor), owner))
}

/// A SID copied into storage owned by this process, so it outlives the
/// token handle and the `GetTokenInformation` buffer.
pub(super) struct OwnedSid(Vec<u32>);

impl OwnedSid {
    fn as_ptr(&self) -> Sid {
        self.0.as_ptr().cast::<c_void>().cast_mut()
    }
}

/// Closes the token handle on every return path.
pub(super) struct Handle(*mut c_void);

impl Drop for Handle {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

/// Copy the token's default owner SID while the API buffer is alive. A raw
/// pointer into a local buffer cannot outlive this call.
pub(super) fn token_owner(token: *mut c_void) -> std::io::Result<OwnedSid> {
    // `TOKEN_OWNER` or `TOKEN_USER` starts with one pointer-aligned SID
    // pointer; the buffer is oversized so neither class needs a size query.
    let mut buffer = [0usize; 32];
    let mut returned = 0u32;
    let status = unsafe {
        GetTokenInformation(
            token,
            TOKEN_OWNER_CLASS,
            buffer.as_mut_ptr().cast::<c_void>(),
            std::mem::size_of_val(&buffer) as u32,
            &mut returned,
        )
    };
    if status == 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: the API wrote one pointer-aligned field at the buffer start.
    let owner = unsafe { buffer.as_ptr().read_unaligned() } as Sid;
    if !owner.is_null() {
        return copy_sid(owner);
    }
    // The token has no default owner; fall back to its user SID.
    let status = unsafe {
        GetTokenInformation(
            token,
            TOKEN_USER_CLASS,
            buffer.as_mut_ptr().cast::<c_void>(),
            std::mem::size_of_val(&buffer) as u32,
            &mut returned,
        )
    };
    if status == 0 {
        return Err(std::io::Error::last_os_error());
    }
    let owner = unsafe { buffer.as_ptr().read_unaligned() } as Sid;
    if owner.is_null() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "the process token has no owner",
        ));
    }
    copy_sid(owner)
}

pub(super) fn copy_sid(sid: Sid) -> std::io::Result<OwnedSid> {
    let length = unsafe { GetLengthSid(sid) };
    if length == 0 {
        return Err(std::io::Error::last_os_error());
    }
    // `u32` storage keeps the copy aligned for `EqualSid`.
    let mut storage = vec![0u32; (length as usize).div_ceil(4)];
    let copied = unsafe { CopySid(length, storage.as_mut_ptr().cast::<c_void>(), sid) };
    if copied == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(OwnedSid(storage))
}

/// Default owner SID of the account running this process, taken from its
/// access token. The process object owner says who created the process; a
/// launcher can set a different one, and it is not the owner that new files
/// and directories receive.
pub(super) fn process_owner() -> std::io::Result<OwnedSid> {
    let mut token: *mut c_void = ptr::null_mut();
    // SAFETY: the pseudo handle is valid for the process lifetime.
    let opened = unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) };
    if opened == 0 {
        return Err(std::io::Error::last_os_error());
    }
    let token = Handle(token);
    token_owner(token.0)
}

/// True when `handle` is owned by the account running the agent. Used to
/// check a write root before a working directory is created in it.
pub(crate) fn require_agent_owner(handle: &std::fs::File) -> std::io::Result<()> {
    let handle = handle.as_raw_handle().cast::<c_void>();
    let (_descriptor, owner) = read_handle_owner(handle, SE_FILE_OBJECT)?;
    let agent = process_owner()?;
    // SAFETY: both SIDs are live for the duration of the call.
    if unsafe { EqualSid(owner, agent.as_ptr()) } == 0 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "write root is owned by another principal",
        ));
    }
    Ok(())
}

/// True when both handles name the same owner SID.
pub(crate) fn same_owner(left: &std::fs::File, right: &std::fs::File) -> std::io::Result<bool> {
    let left_handle = left.as_raw_handle().cast::<c_void>();
    let right_handle = right.as_raw_handle().cast::<c_void>();
    let (_left_descriptor, left_owner) = read_handle_owner(left_handle, SE_FILE_OBJECT)?;
    let (_right_descriptor, right_owner) = read_handle_owner(right_handle, SE_FILE_OBJECT)?;
    // SAFETY: both SIDs are live for the duration of the call.
    Ok(unsafe { EqualSid(left_owner, right_owner) } != 0)
}

/// Replace the open directory's DACL with a protected grant for its owner.
/// A directory owned by another principal is refused: otherwise that
/// principal could supply the token or recovery record the agent reads.
/// The owner must also be the account running the agent, so a privileged
/// agent cannot adopt a foreign write root by rewriting its permissions.
///
/// Both callers hold a read handle to the same entry, and cap-std opens
/// directories without `FILE_SHARE_DELETE`, so the entry cannot be swapped
/// between the two handles.
pub(crate) fn restrict_to_owner(
    target: &std::fs::File,
    root: &std::fs::File,
) -> std::io::Result<()> {
    let target_handle = target.as_raw_handle().cast::<c_void>();
    let root_handle = root.as_raw_handle().cast::<c_void>();
    let (_target_descriptor, owner) = read_handle_owner(target_handle, SE_FILE_OBJECT)?;
    let (_root_descriptor, root_owner) = read_handle_owner(root_handle, SE_FILE_OBJECT)?;
    let agent_owner = process_owner()?;
    if unsafe { EqualSid(owner, root_owner) } == 0
        || unsafe { EqualSid(owner, agent_owner.as_ptr()) } == 0
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "working directory or write root is owned by another principal",
        ));
    }
    let mut storage = [0u32; ACL_STORAGE_WORDS];
    let acl = storage.as_mut_ptr().cast::<c_void>();
    let size = std::mem::size_of_val(&storage) as u32;
    if unsafe { InitializeAcl(acl, size, ACL_REVISION) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    let added =
        unsafe { AddAccessAllowedAceEx(acl, ACL_REVISION, OWNER_ONLY_INHERIT, GENERIC_ALL, owner) };
    if added == 0 {
        return Err(std::io::Error::last_os_error());
    }
    let status = unsafe {
        SetSecurityInfo(
            target_handle,
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            ptr::null_mut(),
            ptr::null_mut(),
            acl,
            ptr::null(),
        )
    };
    if status == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(error(status))
    }
}

/// True when `target` already carries exactly the protected
/// owner-only DACL `restrict_to_owner` would set. Used for existing
/// working directories: re-setting the DACL on a directory that
/// already holds staged entries propagates its inheritable ACE to
/// those children and rewrites their inherited ACEs, changing the
/// staged original's access policy. Verification changes nothing.
pub(crate) fn is_owner_only_protected(
    target: &std::fs::File,
    root: &std::fs::File,
) -> std::io::Result<bool> {
    let target_handle = target.as_raw_handle().cast::<c_void>();
    let root_handle = root.as_raw_handle().cast::<c_void>();
    let (_target_descriptor, owner) = read_handle_owner(target_handle, SE_FILE_OBJECT)?;
    let (_root_descriptor, root_owner) = read_handle_owner(root_handle, SE_FILE_OBJECT)?;
    let agent_owner = process_owner()?;
    if unsafe { EqualSid(owner, root_owner) } == 0
        || unsafe { EqualSid(owner, agent_owner.as_ptr()) } == 0
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "working directory or write root is owned by another principal",
        ));
    }
    let mut dacl: *mut c_void = ptr::null_mut();
    let mut descriptor: *mut c_void = ptr::null_mut();
    let status = unsafe {
        GetSecurityInfo(
            target_handle,
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            ptr::null_mut(),
            ptr::null_mut(),
            &mut dacl,
            ptr::null_mut(),
            &mut descriptor,
        )
    };
    if status != ERROR_SUCCESS {
        return Err(error(status));
    }
    let _descriptor_guard = Descriptor(descriptor);
    if dacl.is_null() {
        return Ok(false);
    }
    // `SECURITY_DESCRIPTOR.Control` is the `u16` at offset 2.
    let control = unsafe { (descriptor.cast::<u8>().add(2) as *const u16).read_unaligned() };
    if control & SE_DACL_PROTECTED == 0 {
        return Ok(false);
    }
    // The kernel stores the owner-only grant restrict_to_owner sets as
    // two ACEs: an explicit access-allowed ACE (mask mapped from
    // GENERIC_ALL) plus an inherit-only ACE carrying GENERIC_ALL.
    // Owner-only therefore means: protected, at least one ACE, and
    // every ACE an access-allowed grant to the owner SID with no
    // flags outside the explicit/inherit-only pair just described.
    let bytes = dacl.cast::<u8>();
    let acl_size = unsafe { (bytes.add(2) as *const u16).read_unaligned() } as usize;
    let ace_count = unsafe { (bytes.add(4) as *const u16).read_unaligned() } as usize;
    if ace_count == 0 || acl_size < 8 {
        return Ok(false);
    }
    let mut offset = 8usize;
    for _ in 0..ace_count {
        if offset + 12 > acl_size {
            return Ok(false);
        }
        let ace_type = unsafe { *bytes.add(offset) };
        let ace_flags = unsafe { *bytes.add(offset + 1) } as u32;
        let ace_size = unsafe { (bytes.add(offset + 2) as *const u16).read_unaligned() } as usize;
        if ace_size < 12 || offset + ace_size > acl_size {
            return Ok(false);
        }
        // ACCESS_ALLOWED_ACE_TYPE; flags are either none (explicit) or
        // OBJECT_INHERIT|CONTAINER_INHERIT|INHERIT_ONLY (0x0B).
        if ace_type != 0 || (ace_flags != 0 && ace_flags != 0x0B) {
            return Ok(false);
        }
        let ace_sid = unsafe { bytes.add(offset + 8).cast::<c_void>() };
        if unsafe { EqualSid(ace_sid, owner) } == 0 {
            return Ok(false);
        }
        offset += ace_size;
    }
    Ok(offset == acl_size)
}

/// Raw DACL bytes of `path` (test helper for propagation checks).
#[cfg(test)]
pub(crate) fn dacl_bytes(path: &Path) -> std::io::Result<Vec<u8>> {
    let (_descriptor, dacl) = read_dacl(path)?;
    if dacl.is_null() {
        return Ok(Vec::new());
    }
    let size = unsafe { (dacl.cast::<u8>().add(2) as *const u16).read_unaligned() } as usize;
    Ok(unsafe { std::slice::from_raw_parts(dacl.cast::<u8>(), size) }.to_vec())
}

/// Volume serial + 64-bit file index of an open file, for confirming a
/// published destination still names the replacement this call wrote.
/// FILETIME fields are two DWORDs each in the SDK layout.
pub(crate) fn handle_file_identity(file: &std::fs::File) -> Option<(u32, u32, u32)> {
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
            handle: *mut c_void,
            information: *mut ByHandleFileInformation,
        ) -> i32;
    }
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
    if unsafe { GetFileInformationByHandle(file.as_raw_handle().cast::<c_void>(), &mut info) } == 0
    {
        return None;
    }
    Some((
        info.volume_serial_number,
        info.file_index_high,
        info.file_index_low,
    ))
}

/// Read `file`'s DACL through its handle. The returned descriptor must
/// stay alive while the DACL pointer is used.
pub(super) fn read_handle_dacl(file: &std::fs::File) -> std::io::Result<(Descriptor, *mut c_void)> {
    let mut dacl: *mut c_void = ptr::null_mut();
    let mut descriptor: *mut c_void = ptr::null_mut();
    let status = unsafe {
        GetSecurityInfo(
            file.as_raw_handle().cast::<c_void>(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            ptr::null_mut(),
            ptr::null_mut(),
            &mut dacl,
            ptr::null_mut(),
            &mut descriptor,
        )
    };
    if status != ERROR_SUCCESS {
        return Err(error(status));
    }
    Ok((Descriptor(descriptor), dacl))
}

/// Read `file`'s mandatory integrity label ACL through its handle.
pub(super) fn read_handle_label(
    file: &std::fs::File,
) -> std::io::Result<(Descriptor, *mut c_void)> {
    let mut descriptor: *mut c_void = ptr::null_mut();
    let status = unsafe {
        GetSecurityInfo(
            file.as_raw_handle().cast::<c_void>(),
            SE_FILE_OBJECT,
            LABEL_SECURITY_INFORMATION,
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
            &mut descriptor,
        )
    };
    if status != ERROR_SUCCESS {
        return Err(error(status));
    }
    let mut present: i32 = 0;
    let mut sacl: *mut c_void = ptr::null_mut();
    let mut defaulted: i32 = 0;
    if unsafe { GetSecurityDescriptorSacl(descriptor, &mut present, &mut sacl, &mut defaulted) }
        == 0
    {
        return Err(std::io::Error::last_os_error());
    }
    let label = if present != 0 && !sacl.is_null() {
        sacl
    } else {
        ptr::null_mut()
    };
    Ok((Descriptor(descriptor), label))
}

/// Prove `file`'s DACL and label can be read through this handle
/// (READ_CONTROL only). Used before staging so a target whose policy
/// cannot be supplied never moves into quarantine.
pub(crate) fn require_policy_readable(file: &std::fs::File) -> std::io::Result<()> {
    let _ = read_handle_dacl(file)?;
    let _ = read_handle_label(file)?;
    Ok(())
}

/// Copy DACL and mandatory label from an opened source handle onto an opened target handle.
pub(crate) fn copy_dacl_from_handle_to_handle(
    source: &std::fs::File,
    target: &std::fs::File,
) -> std::io::Result<()> {
    let (_dacl_descriptor, dacl) = read_handle_dacl(source)?;
    let (_label_descriptor, label) = read_handle_label(source)?;
    let label = (!label.is_null()).then_some(label);
    write_dacl_to_handle(target, dacl.cast_const(), label)
}

#[cfg(test)]
pub(crate) fn copy_dacl_from_handle(source: &std::fs::File, to: &Path) -> std::io::Result<()> {
    let (_dacl_descriptor, dacl) = read_handle_dacl(source)?;
    let (_label_descriptor, label) = read_handle_label(source)?;
    let label = (!label.is_null()).then_some(label);
    write_dacl(to, dacl.cast_const(), label)
}

#[cfg(test)]
pub(crate) fn copy_dacl(from: &Path, to: &Path) -> std::io::Result<()> {
    let (_descriptor, dacl) = read_dacl(from)?;
    // The mandatory integrity label travels with the DACL: copying
    // only the DACL would publish the replacement under the temp
    // file's default label. A label read failure fails closed here,
    // like a DACL failure.
    let (_label_descriptor, label) = read_label(from)?;
    let label = (!label.is_null()).then_some(label);
    write_dacl(to, dacl, label)
}

/// Refuse when `path` is owned by another principal. The replacement
/// temp file keeps the agent's owner, so publishing it over a foreign
/// file would silently change owner-relative access (the old owner's
/// implicit rights, and any OWNER RIGHTS grant, would move to the
/// agent). The Unix path preserves uid/gid instead.
pub(crate) fn require_path_agent_owner(path: &Path) -> std::io::Result<()> {
    let mut name = wide(path);
    let mut owner: Sid = ptr::null_mut();
    let mut descriptor: *mut c_void = ptr::null_mut();
    let status = unsafe {
        GetNamedSecurityInfoW(
            name.as_mut_ptr(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION,
            &mut owner,
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
            &mut descriptor,
        )
    };
    if status != ERROR_SUCCESS {
        return Err(error(status));
    }
    let _descriptor = Descriptor(descriptor);
    let agent = process_owner()?;
    // SAFETY: both SIDs are live for the duration of the call.
    if unsafe { EqualSid(owner, agent.as_ptr()) } == 0 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "file is owned by another principal",
        ));
    }
    Ok(())
}

/// Hand `path` to this process's primary group, for the
/// different-owner overwrite test. Enables SeTakeOwnershipPrivilege
/// on this process token, then hands `path` to a fabricated foreign
/// SID. Test runners execute as administrators, as does this build
/// machine; without the privilege the owner change itself is refused
/// and the test fails at the fixture, visibly.
#[cfg(test)]
pub(crate) fn set_foreign_owner_for_test(path: &Path) -> std::io::Result<()> {
    const TOKEN_ADJUST_PRIVILEGES: u32 = 0x20;
    const SE_PRIVILEGE_ENABLED: u32 = 0x2;
    // SDK layout: LUID is two 32-bit members (4-byte alignment), so
    // the first LUID_AND_ATTRIBUTES entry starts at offset 4.
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Luid {
        low: u32,
        high: i32,
    }
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct LuidAndAttributes {
        luid: Luid,
        attributes: u32,
    }
    #[repr(C)]
    struct TokenPrivileges {
        count: u32,
        privileges: [LuidAndAttributes; 2],
    }
    let mut token: *mut c_void = ptr::null_mut();
    let opened = unsafe {
        OpenProcessToken(
            GetCurrentProcess(),
            TOKEN_QUERY | TOKEN_ADJUST_PRIVILEGES,
            &mut token,
        )
    };
    if opened == 0 {
        return Err(std::io::Error::last_os_error());
    }
    let token = Handle(token);
    let wide_text =
        |text: &str| -> Vec<u16> { text.encode_utf16().chain(std::iter::once(0)).collect() };
    // Assigning an arbitrary owner SID needs SeRestorePrivilege;
    // SeTakeOwnershipPrivilege alone still refuses with 1307.
    let mut entries = [LuidAndAttributes {
        luid: Luid { low: 0, high: 0 },
        attributes: SE_PRIVILEGE_ENABLED,
    }; 2];
    for (index, privilege_name) in ["SeTakeOwnershipPrivilege", "SeRestorePrivilege"]
        .iter()
        .enumerate()
    {
        let name = wide_text(privilege_name);
        let mut luid = Luid { low: 0, high: 0 };
        if unsafe {
            LookupPrivilegeValueW(
                ptr::null(),
                name.as_ptr(),
                &mut luid as *mut Luid as *mut u64,
            )
        } == 0
        {
            return Err(std::io::Error::last_os_error());
        }
        entries[index].luid = luid;
    }
    let privileges = TokenPrivileges {
        count: 2,
        privileges: entries,
    };
    if unsafe {
        AdjustTokenPrivileges(
            token.0,
            0,
            &privileges as *const TokenPrivileges as *const c_void,
            std::mem::size_of::<TokenPrivileges>() as u32,
            ptr::null_mut(),
            ptr::null_mut(),
        )
    } == 0
    {
        return Err(std::io::Error::last_os_error());
    }
    // AdjustTokenPrivileges also returns success when the privilege is
    // not assigned to the token (ERROR_NOT_ALL_ASSIGNED = 1300); only
    // that outcome means this host cannot run the fixture.
    if std::io::Error::last_os_error().raw_os_error() == Some(1300) {
        return Err(std::io::Error::from_raw_os_error(1300));
    }
    let mut foreign: Sid = ptr::null_mut();
    let sid_text = wide_text("S-1-5-21-1111111111-2222222222-3333333333-1001");
    if unsafe { ConvertStringSidToSidW(sid_text.as_ptr(), &mut foreign) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    struct SidGuard(Sid);
    impl Drop for SidGuard {
        fn drop(&mut self) {
            unsafe { LocalFree(self.0) };
        }
    }
    let _foreign = SidGuard(foreign);
    let mut name = wide(path);
    let status = unsafe {
        SetNamedSecurityInfoW(
            name.as_mut_ptr(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION,
            foreign,
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
        )
    };
    if status != ERROR_SUCCESS {
        return Err(error(status));
    }
    Ok(())
}

/// Stamp `path` with the HIGH mandatory integrity label (test setup).
#[cfg(test)]
pub(crate) fn set_high_label_for_test(path: &Path) -> std::io::Result<()> {
    // S-1-16-12288 (WinMandatoryLevelHighSid) as raw SID bytes:
    // revision 1, one sub-authority, authority 16, RID 12288. The
    // sub-authority count must be 1: a count of 2 makes the kernel
    // store an empty SACL instead of the label.
    let sid_storage: [u8; 12] = [1, 1, 0, 0, 0, 0, 0, 16, 0x00, 0x30, 0, 0];
    let size = sid_storage.len() as u32;
    // ACL { Revision, Sbz1, AclSize, AceCount, Sbz2 } holding one
    // SYSTEM_MANDATORY_LABEL_ACE { AceType, AceFlags, AceSize, Mask, Sid }.
    const ACL_REVISION: u8 = 2;
    const SYSTEM_MANDATORY_LABEL_ACE_TYPE: u8 = 0x11;
    const SYSTEM_MANDATORY_LABEL_NO_WRITE_UP: u32 = 0x1;
    let ace_size = 8 + size as usize;
    let acl_size = 8 + ace_size;
    let mut acl = vec![0u8; acl_size];
    acl[0] = ACL_REVISION;
    acl[2..4].copy_from_slice(&(acl_size as u16).to_le_bytes());
    acl[4..6].copy_from_slice(&1u16.to_le_bytes());
    acl[8] = SYSTEM_MANDATORY_LABEL_ACE_TYPE;
    acl[9] = 0;
    acl[10..12].copy_from_slice(&(ace_size as u16).to_le_bytes());
    acl[12..16].copy_from_slice(&SYSTEM_MANDATORY_LABEL_NO_WRITE_UP.to_le_bytes());
    acl[16..16 + size as usize].copy_from_slice(unsafe {
        std::slice::from_raw_parts(sid_storage.as_ptr().cast::<u8>(), size as usize)
    });
    let ace = acl;
    let mut name = wide(path);
    let status = unsafe {
        SetNamedSecurityInfoW(
            name.as_mut_ptr(),
            SE_FILE_OBJECT,
            LABEL_SECURITY_INFORMATION,
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null(),
            ace.as_ptr().cast::<c_void>(),
        )
    };
    if status != ERROR_SUCCESS {
        return Err(error(status));
    }
    Ok(())
}

/// The integrity level RID of `path`'s mandatory label, if it has one.
#[cfg(test)]
pub(crate) fn mandatory_label_rid(path: &Path) -> Option<u32> {
    let (_descriptor, label) = read_label(path).ok()?;
    if label.is_null() {
        return None;
    }
    // SAFETY: label is an ACL whose first ACE is the mandatory label;
    // its Sid starts after the 8-byte ACL header and the 8-byte ACE
    // header. The last sub-authority is the integrity RID.
    let sid = unsafe { label.cast::<u8>().add(16) };
    let count = unsafe { *sid.add(1) } as usize;
    if count == 0 {
        return None;
    }
    let rid_at = 8 + 4 * (count - 1);
    let rid = unsafe { (sid.add(rid_at) as *const u32).read_unaligned() };
    Some(rid)
}

#[cfg(test)]
pub(crate) fn dacl_is_protected(path: &Path) -> std::io::Result<bool> {
    let (descriptor, _dacl) = read_dacl(path)?;
    // `SECURITY_DESCRIPTOR.Control` is the `u16` at offset 2.
    let control = unsafe {
        descriptor
            .0
            .cast::<u8>()
            .add(2)
            .cast::<u16>()
            .read_unaligned()
    };
    Ok(control & SE_DACL_PROTECTED != 0)
}

#[cfg(test)]
mod reparse_tests {
    use super::REPARSE_TAG_NAME_SURROGATE;

    #[test]
    fn reparse_tag_mask_separates_surrogates_from_content_tags() {
        const SYMLINK: u32 = 0xA000_000C;
        const MOUNT_POINT: u32 = 0xA000_0003;
        const WOF: u32 = 0x8000_0017;
        const CLOUD: u32 = 0x9000_001A;
        assert_ne!(SYMLINK & REPARSE_TAG_NAME_SURROGATE, 0);
        assert_ne!(MOUNT_POINT & REPARSE_TAG_NAME_SURROGATE, 0);
        assert_eq!(WOF & REPARSE_TAG_NAME_SURROGATE, 0);
        assert_eq!(CLOUD & REPARSE_TAG_NAME_SURROGATE, 0);
    }
}
