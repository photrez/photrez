use std::io::Write;
use std::path::Path;

use serde_json::Value;
/// Builds a handshake token from fresh random bytes. The process id and the
/// listening port are deliberately not inputs, so a local process cannot
/// predict the token from public process information.
pub(super) fn bridge_token() -> Option<String> {
    let mut bytes = [0_u8; 32];
    getrandom::fill(&mut bytes).ok()?;
    let mut token = String::with_capacity(70);
    token.push_str("token-");
    const HEX: &[u8; 16] = b"0123456789abcdef";
    for byte in bytes {
        token.push(char::from(HEX[(byte >> 4) as usize]));
        token.push(char::from(HEX[(byte & 0x0f) as usize]));
    }
    Some(token)
}

/// Win32 DACL work for the token file. The SDK entry points are declared here
/// so no crate is added; advapi32 and kernel32 are present in every Windows
/// process. The DACL is set before the first token byte is written.
#[cfg(windows)]
pub(super) mod handshake_acl {
    #![allow(unsafe_code)]
    // SAFETY: only token, SID and named-object DACL calls; every buffer is owned here.
    // Win32 declarations are kept together even when a test-only or alternate
    // path does not call every entry point.
    #![allow(dead_code)]

    use std::ffi::{OsStr, c_void};
    use std::mem::size_of;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::io::FromRawHandle;
    use std::path::Path;
    use std::ptr;

    type Handle = *mut c_void;
    type Sid = *mut c_void;

    const TOKEN_QUERY: u32 = 0x0008;
    const TOKEN_USER_CLASS: u32 = 1;
    const ERROR_INSUFFICIENT_BUFFER: u32 = 122;
    const ERROR_SUCCESS: u32 = 0;
    const SE_FILE_OBJECT: u32 = 1;
    const DACL_SECURITY_INFORMATION: u32 = 0x0004;
    const SECURITY_DESCRIPTOR_REVISION: u32 = 1;
    const SE_DACL_PROTECTED: u16 = 0x1000;
    const GENERIC_WRITE: u32 = 0x4000_0000;
    const CREATE_NEW: u32 = 1;
    const FILE_ATTRIBUTE_NORMAL: u32 = 0x0000_0080;
    const GENERIC_ALL: u32 = 0x1000_0000;
    #[cfg(test)]
    const FILE_ALL_ACCESS: u32 = 0x001F_01FF;
    const ACCESS_ALLOWED_ACE_TYPE: u8 = 0;
    const ACL_REVISION: u8 = 2;

    #[repr(C)]
    struct SecurityAttributes {
        length: u32,
        security_descriptor: *mut c_void,
        inherit_handle: i32,
    }

    #[repr(C)]
    struct SidAndAttributes {
        sid: Sid,
        _attributes: u32,
    }

    #[repr(C)]
    struct TokenUser {
        user: SidAndAttributes,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> Handle;
        fn GetLastError() -> u32;
        fn CloseHandle(handle: Handle) -> i32;
        fn LocalFree(memory: *mut c_void) -> *mut c_void;
        fn CreateFileW(
            file_name: *const u16,
            desired_access: u32,
            share_mode: u32,
            security_attributes: *const SecurityAttributes,
            creation_disposition: u32,
            flags_and_attributes: u32,
            template_file: Handle,
        ) -> Handle;
    }

    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn OpenProcessToken(process: Handle, desired_access: u32, token: *mut Handle) -> i32;
        fn GetTokenInformation(
            token: Handle,
            class: u32,
            information: *mut c_void,
            length: u32,
            returned: *mut u32,
        ) -> i32;
        fn InitializeSecurityDescriptor(descriptor: *mut c_void, revision: u32) -> i32;
        fn SetSecurityDescriptorDacl(
            descriptor: *mut c_void,
            dacl_present: i32,
            dacl: *const c_void,
            dacl_defaulted: i32,
        ) -> i32;
        fn SetSecurityDescriptorControl(
            descriptor: *mut c_void,
            control_bits_of_interest: u16,
            control_bits_to_set: u16,
        ) -> i32;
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
        fn GetAclInformation(
            acl: *mut c_void,
            information: *mut c_void,
            length: u32,
            class: u32,
        ) -> i32;
        fn GetAce(acl: *mut c_void, index: u32, ace: *mut *mut c_void) -> i32;
    }

    fn wide_name(path: &Path) -> Vec<u16> {
        OsStr::new(path.as_os_str())
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    /// SID length from its revision and sub-authority count.
    fn sid_len(sid: *const u8) -> Option<usize> {
        unsafe { (*sid == 1).then_some(8 + 4 * (*sid.add(1) as usize)) }
    }

    /// Copy the current user's SID out of the process token.
    fn current_user_sid() -> Option<Vec<u8>> {
        let mut token: Handle = ptr::null_mut();
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
            return None;
        }
        // u64 words keep the SID pointer inside TOKEN_USER aligned.
        let mut buffer = vec![0_u64; 64];
        let used = loop {
            let mut returned = 0_u32;
            if unsafe {
                GetTokenInformation(
                    token,
                    TOKEN_USER_CLASS,
                    buffer.as_mut_ptr().cast(),
                    (buffer.len() * size_of::<u64>()) as u32,
                    &mut returned,
                )
            } != 0
            {
                break Some(returned as usize);
            }
            if unsafe { GetLastError() } != ERROR_INSUFFICIENT_BUFFER
                || returned as usize <= buffer.len() * size_of::<u64>()
            {
                break None;
            }
            buffer.resize((returned as usize).div_ceil(8), 0);
        };
        let sid = used.and_then(|used| {
            if used < size_of::<TokenUser>() {
                return None;
            }
            let user = unsafe { &*buffer.as_ptr().cast::<TokenUser>() };
            let start = user.user.sid as *const u8;
            if start.is_null() {
                return None;
            }
            let len = sid_len(start)?;
            Some(unsafe { std::slice::from_raw_parts(start, len) }.to_vec())
        });
        unsafe { CloseHandle(token) };
        sid
    }

    /// One allow ACE for the current user, in DWORD-aligned storage.
    fn current_user_dacl(sid: &[u8]) -> Vec<u32> {
        let ace_size = 8 + sid.len();
        let total = 8 + ace_size;
        let mut words = vec![0_u32; total.div_ceil(4)];
        let bytes =
            unsafe { std::slice::from_raw_parts_mut(words.as_mut_ptr().cast::<u8>(), total) };
        bytes[0] = ACL_REVISION;
        bytes[2..4].copy_from_slice(&(total as u16).to_le_bytes());
        bytes[4..6].copy_from_slice(&1_u16.to_le_bytes());
        bytes[8] = ACCESS_ALLOWED_ACE_TYPE;
        bytes[10..12].copy_from_slice(&(ace_size as u16).to_le_bytes());
        bytes[12..16].copy_from_slice(&GENERIC_ALL.to_le_bytes());
        bytes[16..].copy_from_slice(sid);
        words
    }

    /// Atomically create a new file with a protected current-user-only DACL and zero share mode.
    pub(super) fn create_restricted_file(path: &Path) -> std::io::Result<std::fs::File> {
        let sid = current_user_sid().ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "cannot resolve current user SID for handshake file",
            )
        })?;
        let dacl = current_user_dacl(&sid);
        // 64 bytes (8-byte aligned) comfortably exceeds SECURITY_DESCRIPTOR_MIN_LENGTH (40 bytes).
        let mut sd = [0_u64; 8];
        let sd_ptr = sd.as_mut_ptr().cast::<c_void>();
        if unsafe { InitializeSecurityDescriptor(sd_ptr, SECURITY_DESCRIPTOR_REVISION) } == 0 {
            return Err(std::io::Error::last_os_error());
        }
        if unsafe { SetSecurityDescriptorDacl(sd_ptr, 1, dacl.as_ptr().cast(), 0) } == 0 {
            return Err(std::io::Error::last_os_error());
        }
        if unsafe { SetSecurityDescriptorControl(sd_ptr, SE_DACL_PROTECTED, SE_DACL_PROTECTED) }
            == 0
        {
            return Err(std::io::Error::last_os_error());
        }
        let attrs = SecurityAttributes {
            length: size_of::<SecurityAttributes>() as u32,
            security_descriptor: sd_ptr,
            inherit_handle: 0,
        };
        let name = wide_name(path);
        if name[..name.len() - 1].contains(&0) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "handshake path contains an interior NUL",
            ));
        }
        let handle = unsafe {
            CreateFileW(
                name.as_ptr(),
                GENERIC_WRITE,
                0,
                &attrs,
                CREATE_NEW,
                FILE_ATTRIBUTE_NORMAL,
                ptr::null_mut(),
            )
        };
        let invalid = (-1_isize) as Handle;
        if handle == invalid || handle.is_null() {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: CreateFileW returned a fresh, exclusively owned file handle.
        Ok(unsafe { std::fs::File::from_raw_handle(handle) })
    }

    #[cfg(test)]
    pub(crate) fn only_current_user_has_access(path: &Path) -> bool {
        #[repr(C)]
        struct AclSizeInformation {
            ace_count: u32,
            _acl_size: u32,
            _free_space: u32,
        }
        const ACL_SIZE_INFORMATION_CLASS: u32 = 2;

        let Some(expected) = current_user_sid() else {
            return false;
        };
        let mut name = wide_name(path);
        let mut dacl: *mut c_void = ptr::null_mut();
        let mut descriptor: *mut c_void = ptr::null_mut();
        if unsafe {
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
        } != ERROR_SUCCESS
        {
            return false;
        }
        let allowed = unsafe {
            let control = ptr::read_unaligned(descriptor.cast::<u8>().add(2).cast::<u16>());
            let mut info = AclSizeInformation {
                ace_count: 0,
                _acl_size: 0,
                _free_space: 0,
            };
            if control & SE_DACL_PROTECTED == 0
                || dacl.is_null()
                || GetAclInformation(
                    dacl,
                    (&mut info as *mut AclSizeInformation).cast(),
                    size_of::<AclSizeInformation>() as u32,
                    ACL_SIZE_INFORMATION_CLASS,
                ) == 0
                || info.ace_count != 1
            {
                false
            } else {
                let mut ace: *mut c_void = ptr::null_mut();
                if GetAce(dacl, 0, &mut ace) == 0 {
                    false
                } else {
                    let bytes = ace.cast::<u8>();
                    let mask = ptr::read_unaligned(bytes.add(4).cast::<u32>());
                    let start = bytes.add(8);
                    let len = sid_len(start).unwrap_or(0);
                    // Windows may map GENERIC_ALL to FILE_ALL_ACCESS in a DACL.
                    (mask == GENERIC_ALL || mask == FILE_ALL_ACCESS)
                        && *bytes == ACCESS_ALLOWED_ACE_TYPE
                        && len == expected.len()
                        && std::slice::from_raw_parts(start, len) == expected
                }
            }
        };
        unsafe { LocalFree(descriptor) };
        allowed
    }
}

#[cfg(unix)]
pub(super) fn create_handshake_file(path: &Path) -> std::io::Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    // Owner-only mode is set at creation, before any token bytes reach disk.
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
}

#[cfg(windows)]
pub(super) fn create_handshake_file(path: &Path) -> std::io::Result<std::fs::File> {
    // SECURITY: atomic CreateFileW with protected owner-only SECURITY_ATTRIBUTES and share_mode=0 eliminates ACL TOCTOU.
    handshake_acl::create_restricted_file(path)
}

#[cfg(not(any(unix, windows)))]
pub(super) fn create_handshake_file(path: &Path) -> std::io::Result<std::fs::File> {
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
}

pub(super) fn write_handshake(path: &Path, handshake: &Value) -> std::io::Result<String> {
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

    let json = serde_json::to_string(handshake).unwrap_or_default();
    let file_name = path.file_name().ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "handshake path has no file name",
        )
    })?;
    // Write beside the destination so the final publication is a same-volume
    // hard link. Readers only ever see the complete file under `path`.
    let temp = path.with_file_name(format!(
        ".{}.{}.{}.tmp",
        file_name.to_string_lossy(),
        std::process::id(),
        NEXT_TEMP.fetch_add(1, Ordering::Relaxed)
    ));
    // Create the temporary file first, so a failed exclusive create cannot
    // delete an occupant this call did not make. Once the create succeeds,
    // cleanup is armed for every later failure.
    let mut file = create_handshake_file(&temp)?;
    let written = file
        .write_all(json.as_bytes())
        .and_then(|()| file.sync_all());
    drop(file);
    // A hard link publishes the complete file and fails without replacing an
    // occupant, unlike a rename on Unix.
    let publish = written.and_then(|()| std::fs::hard_link(&temp, path));
    let _ = std::fs::remove_file(&temp);
    publish?;
    Ok(json)
}

#[cfg(all(test, windows))]
mod tests {
    use super::{create_handshake_file, handshake_acl};

    #[test]
    fn windows_handshake_file_is_created_with_protected_acl_and_zero_sharing() {
        let dir = std::env::temp_dir().join(format!(
            "photrez-handshake-atomic-acl-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("temp dir created");
        let path = dir.join("handshake.tmp");
        let _ = std::fs::remove_file(&path);

        let file = create_handshake_file(&path).expect("atomic restricted handshake creates");
        let concurrent_read = std::fs::OpenOptions::new().read(true).open(&path);
        assert!(
            concurrent_read.is_err(),
            "zero share mode must block concurrent readers while token bytes are written"
        );
        assert!(
            handshake_acl::only_current_user_has_access(&path),
            "protected current-user-only DACL must be active immediately on creation"
        );
        drop(file);
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
