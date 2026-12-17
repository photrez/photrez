#![allow(unsafe_code)] // SAFETY: this module isolates NtCreateFile and handle-information FFI behind owned handles.

use super::ServiceError;
use std::ffi::{OsStr, OsString, c_void};
use std::fs::File;
use std::io;
use std::mem::{MaybeUninit, size_of};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Component, Path, Prefix};
use std::ptr;

type Handle = *mut c_void;
const OBJ_CASE_INSENSITIVE: u32 = 0x0000_0040;
const OBJ_DONT_REPARSE: u32 = 0x0000_1000;
const REPARSE_TAG_NAME_SURROGATE: u32 = 0x2000_0000;
const FILE_OPEN: u32 = 0x0000_0001;
const FILE_DIRECTORY_FILE: u32 = 0x0000_0001;
const FILE_NON_DIRECTORY_FILE: u32 = 0x0000_0040;
const FILE_SYNCHRONOUS_IO_NONALERT: u32 = 0x0000_0020;
const FILE_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
const FILE_ATTRIBUTE_NORMAL: u32 = 0x0000_0080;
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;
const FILE_READ_DATA: u32 = 0x0000_0001;
const FILE_LIST_DIRECTORY: u32 = 0x0000_0001;
const FILE_TRAVERSE: u32 = 0x0000_0020;
const FILE_READ_ATTRIBUTES: u32 = 0x0000_0080;
const SYNCHRONIZE: u32 = 0x0010_0000;
const FILE_SHARE_ALL: u32 = 0x0000_0007;
const FILE_SHARE_READ: u32 = 0x0000_0001;
const FILE_SHARE_WRITE: u32 = 0x0000_0002;
const FILE_ATTRIBUTE_TAG_INFO_CLASS: i32 = 9;
const STATUS_REPARSE_POINT_ENCOUNTERED: i32 = 0xC000_050B_u32 as i32;
const STATUS_STOPPED_ON_SYMLINK: i32 = 0x8000_002D_u32 as i32;
const STATUS_FILE_IS_A_DIRECTORY: i32 = 0xC000_00BA_u32 as i32;

#[repr(C)]
struct UnicodeString {
    length: u16,
    maximum_length: u16,
    buffer: *mut u16,
}

#[repr(C)]
struct ObjectAttributes {
    length: u32,
    root_directory: Handle,
    object_name: *mut UnicodeString,
    attributes: u32,
    security_descriptor: *mut c_void,
    security_quality_of_service: *mut c_void,
}

#[repr(C)]
struct IoStatusBlock {
    _status: usize,
    _information: usize,
}

#[repr(C)]
#[derive(Default)]
struct FileAttributeTagInfo {
    file_attributes: u32,
    reparse_tag: u32,
}

#[repr(C)]
#[derive(Default)]
struct FileStandardInfo {
    allocation_size: i64,
    end_of_file: i64,
    number_of_links: u32,
    delete_pending: u8,
    directory: u8,
}

#[link(name = "ntdll")]
unsafe extern "system" {
    fn NtCreateFile(
        file_handle: *mut Handle,
        desired_access: u32,
        object_attributes: *const ObjectAttributes,
        io_status_block: *mut IoStatusBlock,
        allocation_size: *const i64,
        file_attributes: u32,
        share_access: u32,
        create_disposition: u32,
        create_options: u32,
        ea_buffer: *const c_void,
        ea_length: u32,
    ) -> i32;
    fn RtlNtStatusToDosError(status: i32) -> u32;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetFileInformationByHandleEx(
        file: Handle,
        information_class: i32,
        information: *mut c_void,
        buffer_size: u32,
    ) -> i32;
}

#[derive(Debug)]
pub(super) struct DirectoryHandle(OwnedHandle);

// The drive/UNC root is opened once; descendants are always opened relative
// to that handle. DOS-device and UNC-provider root resolution itself is
// performed by the Windows I/O manager.
pub(super) fn directory_identity(_handle: &DirectoryHandle) -> Option<(u64, u64)> {
    // The component-wise OBJ_DONT_REPARSE traversal below the canonical root
    // is the binding on Windows; no stable handle identity is exposed here.
    None
}

pub(super) fn open_directory_path(path: &Path) -> Result<DirectoryHandle, ServiceError> {
    let (root_path, names) = root_and_components(path)?;
    let mut current = open_directory_nt(None, &root_path)?;
    for name in names {
        current = open_directory_at(&current, &name)?;
    }
    Ok(DirectoryHandle(current))
}

pub(super) fn open_beneath(root: &DirectoryHandle, relative: &Path) -> Result<File, ServiceError> {
    let components: Vec<Component<'_>> = relative.components().collect();
    let Some((leaf, ancestors)) = components.split_last() else {
        return Err(ServiceError::Validation(
            "Read path has no file name".to_owned(),
        ));
    };
    let mut opened: Vec<OwnedHandle> = Vec::with_capacity(ancestors.len());
    for (index, component) in ancestors.iter().enumerate() {
        let Component::Normal(name) = component else {
            return Err(ServiceError::Validation(
                "Read path is not a normalized relative path".to_owned(),
            ));
        };
        let parent = if index == 0 {
            &root.0
        } else {
            &opened[index - 1]
        };
        opened.push(open_directory_at(parent, name)?);
    }
    let Component::Normal(name) = leaf else {
        return Err(ServiceError::Validation(
            "Read path has no file name".to_owned(),
        ));
    };
    let parent = opened.last().unwrap_or(&root.0);
    open_file_under(parent, name)
}

pub(super) fn open_file_at(parent: &DirectoryHandle, name: &OsStr) -> Result<File, ServiceError> {
    open_file_under(&parent.0, name)
}

fn open_file_under(parent: &OwnedHandle, name: &OsStr) -> Result<File, ServiceError> {
    validate_leaf(name)?;
    let parent = parent.as_raw_handle();
    // Open the reparse point itself first, so a name-surrogate leaf is seen
    // and rejected instead of followed.
    let handle = open_nt(Some(parent), name, false, FILE_OPEN_REPARSE_POINT)?;
    let handle = follow_content_reparse_point(parent, name, handle)?;
    verify_handle(&handle, false)?;
    Ok(File::from(handle))
}

pub(super) fn open_read_file(path: &Path) -> Result<File, ServiceError> {
    let parent = path
        .parent()
        .ok_or_else(|| ServiceError::Validation("Read path has no parent directory".to_owned()))?;
    let name = path
        .file_name()
        .ok_or_else(|| ServiceError::Validation("Read path has no file name".to_owned()))?;
    open_file_at(&open_directory_path(parent)?, name)
}

fn open_directory_at(parent: &OwnedHandle, name: &OsStr) -> Result<OwnedHandle, ServiceError> {
    validate_leaf(name)?;
    open_directory_nt(Some(parent.as_raw_handle()), name)
}

fn open_directory_nt(root: Option<Handle>, name: &OsStr) -> Result<OwnedHandle, ServiceError> {
    let handle = open_nt(root, name, true, FILE_OPEN_REPARSE_POINT)?;
    verify_handle(&handle, true)?;
    Ok(handle)
}

fn open_attributes(root: Option<Handle>) -> u32 {
    // `\??\X:` is an object-manager symlink to the volume device, and Windows
    // 10 19045 rejects OBJ_DONT_REPARSE on that root open. Relative opens below
    // a verified directory handle keep it: a single component there must never
    // be traversed as a reparse point.
    if root.is_some() {
        OBJ_CASE_INSENSITIVE | OBJ_DONT_REPARSE
    } else {
        OBJ_CASE_INSENSITIVE
    }
}

fn is_name_surrogate_reparse_tag(tag: u32) -> bool {
    tag & REPARSE_TAG_NAME_SURROGATE != 0
}

fn is_reparse_point(attributes: &FileAttributeTagInfo) -> bool {
    attributes.file_attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

fn reparse_point_error() -> ServiceError {
    ServiceError::Validation("Read path contains a reparse point".to_owned())
}

fn open_nt(
    root: Option<Handle>,
    name: &OsStr,
    directory: bool,
    reparse_option: u32,
) -> Result<OwnedHandle, ServiceError> {
    let mut wide: Vec<u16> = name.encode_wide().collect();
    let byte_length = wide
        .len()
        .checked_mul(size_of::<u16>())
        .and_then(|length| u16::try_from(length).ok())
        .filter(|length| *length != 0)
        .ok_or_else(|| ServiceError::Validation("Read path component is too long".to_owned()))?;
    if wide.contains(&0) {
        return Err(ServiceError::Validation(
            "Read path contains an invalid component".to_owned(),
        ));
    }

    let mut unicode_name = UnicodeString {
        length: byte_length,
        maximum_length: byte_length,
        buffer: wide.as_mut_ptr(),
    };
    let attributes = ObjectAttributes {
        length: size_of::<ObjectAttributes>() as u32,
        root_directory: root.unwrap_or(ptr::null_mut()),
        object_name: &mut unicode_name,
        attributes: open_attributes(root),
        security_descriptor: ptr::null_mut(),
        security_quality_of_service: ptr::null_mut(),
    };
    let mut output = ptr::null_mut();
    let mut status_block = MaybeUninit::<IoStatusBlock>::zeroed();
    let create_options = reparse_option
        | FILE_SYNCHRONOUS_IO_NONALERT
        | if directory {
            FILE_DIRECTORY_FILE
        } else {
            FILE_NON_DIRECTORY_FILE
        };
    let desired_access = if directory {
        FILE_LIST_DIRECTORY | FILE_TRAVERSE | FILE_READ_ATTRIBUTES | SYNCHRONIZE
    } else {
        FILE_READ_DATA | FILE_READ_ATTRIBUTES | SYNCHRONIZE
    };

    // SAFETY: all pointers refer to live stack/UTF-16 storage for this call; RootDirectory is an
    // owned open handle or null for the absolute root, and NtCreateFile retains no caller pointer.
    let status = unsafe {
        NtCreateFile(
            &mut output,
            desired_access,
            &attributes,
            status_block.as_mut_ptr(),
            ptr::null(),
            FILE_ATTRIBUTE_NORMAL,
            // Directory handles must not share delete access: while held,
            // no other process can rename or delete that directory, so an
            // ancestor cannot move outside the root mid-walk. The leaf
            // file keeps full sharing (renaming it does not change the
            // opened file).
            if directory {
                FILE_SHARE_READ | FILE_SHARE_WRITE
            } else {
                FILE_SHARE_ALL
            },
            FILE_OPEN,
            create_options,
            ptr::null(),
            0,
        )
    };
    if status < 0 {
        return Err(nt_status_error(status));
    }
    if output.is_null() {
        return Err(ServiceError::Internal(
            "NtCreateFile returned an empty handle".to_owned(),
        ));
    }
    // SAFETY: NtCreateFile succeeded and returned a unique live kernel handle; OwnedHandle closes it.
    let handle = unsafe { OwnedHandle::from_raw_handle(output) };
    Ok(handle)
}

/// A non-name-surrogate reparse point (CompactOS/WOF, cloud placeholder) is
/// content metadata on the file itself, not a path redirection. Opening with
/// FILE_OPEN_REPARSE_POINT only exposes the reparse data, so reopen the same
/// validated leaf through it and let the filter driver serve the real bytes.
/// A leaf swapped to a name surrogate in between is rejected, not followed.
fn follow_content_reparse_point(
    parent: Handle,
    name: &OsStr,
    handle: OwnedHandle,
) -> Result<OwnedHandle, ServiceError> {
    let attributes = attribute_tag(&handle)?;
    if !is_reparse_point(&attributes) || is_name_surrogate_reparse_tag(attributes.reparse_tag) {
        return Ok(handle);
    }
    drop(handle);
    let reopened = open_nt(Some(parent), name, false, 0)?;
    let attributes = attribute_tag(&reopened)?;
    if is_reparse_point(&attributes) && is_name_surrogate_reparse_tag(attributes.reparse_tag) {
        return Err(reparse_point_error());
    }
    Ok(reopened)
}

fn attribute_tag(handle: &OwnedHandle) -> Result<FileAttributeTagInfo, ServiceError> {
    let mut attributes = FileAttributeTagInfo::default();
    // SAFETY: handle is live and owned, and attributes is a writable, correctly sized struct.
    let ok = unsafe {
        GetFileInformationByHandleEx(
            handle.as_raw_handle(),
            FILE_ATTRIBUTE_TAG_INFO_CLASS,
            &mut attributes as *mut _ as *mut c_void,
            size_of::<FileAttributeTagInfo>() as u32,
        )
    };
    if ok == 0 {
        return Err(ServiceError::Io(io::Error::last_os_error()));
    }
    Ok(attributes)
}

fn verify_handle(handle: &OwnedHandle, directory: bool) -> Result<(), ServiceError> {
    let raw = handle.as_raw_handle();
    let attributes = attribute_tag(handle)?;
    if is_reparse_point(&attributes) && is_name_surrogate_reparse_tag(attributes.reparse_tag) {
        return Err(reparse_point_error());
    }

    let mut standard = FileStandardInfo::default();
    // SAFETY: raw is a live owned handle and standard points to a writable, correctly sized struct.
    let ok = unsafe {
        GetFileInformationByHandleEx(
            raw,
            1,
            &mut standard as *mut _ as *mut c_void,
            size_of::<FileStandardInfo>() as u32,
        )
    };
    if ok == 0 {
        return Err(ServiceError::Io(io::Error::last_os_error()));
    }
    if (standard.directory != 0) != directory {
        return Err(ServiceError::Validation(if directory {
            "Read path ancestor must be a directory".to_owned()
        } else {
            "Read path must be a regular file".to_owned()
        }));
    }
    Ok(())
}

fn nt_status_error(status: i32) -> ServiceError {
    if status == STATUS_REPARSE_POINT_ENCOUNTERED || status == STATUS_STOPPED_ON_SYMLINK {
        return reparse_point_error();
    }
    if status == STATUS_FILE_IS_A_DIRECTORY {
        return ServiceError::Validation("Read path must be a regular file".to_owned());
    }
    // SAFETY: RtlNtStatusToDosError is a pure conversion of the NTSTATUS value and has no pointer args.
    let win32_error = unsafe { RtlNtStatusToDosError(status) };
    ServiceError::Io(io::Error::from_raw_os_error(win32_error as i32))
}

fn root_and_components(path: &Path) -> Result<(OsString, Vec<OsString>), ServiceError> {
    let mut components = path.components();
    let prefix = match components.next() {
        Some(Component::Prefix(prefix)) => prefix.kind(),
        _ => {
            return Err(ServiceError::Validation(
                "Read path must be an absolute Windows path".to_owned(),
            ));
        }
    };
    let root = match prefix {
        Prefix::Disk(disk) | Prefix::VerbatimDisk(disk) => {
            let mut root = OsString::from(r"\??\");
            root.push(char::from(disk).to_string());
            root.push(":");
            root.push("\u{5c}");
            root
        }
        Prefix::UNC(server, share) | Prefix::VerbatimUNC(server, share) => {
            let mut root = OsString::from(r"\??\UNC\");
            root.push(server);
            root.push("\u{5c}");
            root.push(share);
            root.push("\u{5c}");
            root
        }
        Prefix::Verbatim(verbatim) => {
            let verbatim = verbatim.to_string_lossy();
            let Some(rest) = verbatim.strip_prefix(r"\\?\") else {
                return Err(ServiceError::Validation(
                    "Read path has an unsupported Windows prefix".to_owned(),
                ));
            };
            let mut root = OsString::from(r"\??\");
            root.push(rest);
            root.push("\u{5c}");
            root
        }
        _ => {
            return Err(ServiceError::Validation(
                "Read path has an unsupported Windows prefix".to_owned(),
            ));
        }
    };
    if !matches!(components.next(), Some(Component::RootDir)) {
        return Err(ServiceError::Validation(
            "Read path must have a root directory".to_owned(),
        ));
    }
    let mut names = Vec::new();
    for component in components {
        match component {
            Component::Normal(name) => names.push(name.to_os_string()),
            _ => {
                return Err(ServiceError::Validation(
                    "Read path is not a normalized absolute path".to_owned(),
                ));
            }
        }
    }
    Ok((root, names))
}

fn validate_leaf(name: &OsStr) -> Result<(), ServiceError> {
    let mut components = Path::new(name).components();
    if matches!(components.next(), Some(Component::Normal(_))) && components.next().is_none() {
        Ok(())
    } else {
        Err(ServiceError::Validation(
            "Read path has an invalid file component".to_owned(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::{
        OBJ_CASE_INSENSITIVE, OBJ_DONT_REPARSE, is_name_surrogate_reparse_tag, open_attributes,
    };
    use std::ffi::c_void;
    use std::ptr;

    // IO_REPARSE_TAG_SYMLINK and IO_REPARSE_TAG_MOUNT_POINT are name
    // surrogates: the I/O manager substitutes their target for the path.
    const SYMLINK: u32 = 0xA000_000C;
    const MOUNT_POINT: u32 = 0xA000_0003;
    // IO_REPARSE_TAG_WOF (CompactOS) and IO_REPARSE_TAG_CLOUD (OneDrive) are
    // content metadata on the file itself, not path redirections.
    const WOF: u32 = 0x8000_0017;
    const CLOUD: u32 = 0x9000_001A;

    #[test]
    fn root_open_attributes_omit_dont_reparse() {
        let attributes = open_attributes(None);
        assert_eq!(attributes & OBJ_DONT_REPARSE, 0);
        assert_ne!(attributes & OBJ_CASE_INSENSITIVE, 0);
    }

    #[test]
    fn child_open_attributes_require_dont_reparse() {
        let attributes = open_attributes(Some(ptr::dangling_mut::<c_void>()));
        assert_ne!(attributes & OBJ_DONT_REPARSE, 0);
        assert_ne!(attributes & OBJ_CASE_INSENSITIVE, 0);
    }

    #[test]
    fn name_surrogate_reparse_tags_are_recognized() {
        for tag in [SYMLINK, MOUNT_POINT] {
            assert!(is_name_surrogate_reparse_tag(tag), "{tag:#010X}");
        }
    }

    #[test]
    fn non_surrogate_reparse_tags_are_allowed() {
        for tag in [WOF, CLOUD] {
            assert!(!is_name_surrogate_reparse_tag(tag), "{tag:#010X}");
        }
    }
}
