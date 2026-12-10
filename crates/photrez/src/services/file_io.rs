use super::error::ServiceError;
use cap_std::fs::Dir;
use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

#[cfg(unix)]
#[path = "file_io/unix_read.rs"]
mod platform_read;
#[cfg(windows)]
#[path = "file_io/windows_read.rs"]
mod platform_read;
#[cfg(not(any(unix, windows)))]
mod platform_read {
    use super::ServiceError;
    use std::fs::File;
    use std::path::Path;

    #[derive(Debug)]
    pub(super) struct DirectoryHandle;

    pub(super) fn open_directory_path(_path: &Path) -> Result<DirectoryHandle, ServiceError> {
        Ok(DirectoryHandle)
    }

    pub(super) fn directory_identity(_handle: &DirectoryHandle) -> Option<(u64, u64)> {
        None
    }

    pub(super) fn open_beneath(
        _root: &DirectoryHandle,
        _relative: &Path,
    ) -> Result<File, ServiceError> {
        Err(ServiceError::Validation(
            "Handle-bound reads are unsupported on this platform".to_owned(),
        ))
    }

    pub(super) fn open_read_file(_path: &Path) -> Result<File, ServiceError> {
        Err(ServiceError::Validation(
            "Handle-bound reads are unsupported on this platform".to_owned(),
        ))
    }
}

static NEXT_TEMP_FILE_ID: AtomicU64 = AtomicU64::new(1);
const TEMP_FILE_ATTEMPTS: usize = 16;

/// An authorized, canonical `.ptz` destination. Callers cannot construct or
/// modify a target; only `FileIo::authorize_save_target` can issue one.
#[derive(Debug)]
pub struct SaveTarget {
    path: PathBuf,
    root_dir: Option<Dir>,
    relative: Option<PathBuf>,
}

impl SaveTarget {
    /// Read-only view for the service that consumes the authorized target.
    pub fn as_path(&self) -> &Path {
        &self.path
    }

    /// A trusted directory handle and the target path beneath it, when the
    /// authorizer owns roots. Writers resolve every component beneath this
    /// handle so a swapped ancestor cannot redirect a write.
    pub(crate) fn capability(&self) -> Option<(&Dir, &Path)> {
        match (self.root_dir.as_ref(), self.relative.as_ref()) {
            (Some(dir), Some(relative)) => Some((dir, relative)),
            _ => None,
        }
    }
}

/// File path approval and save-target authorization boundary.
pub trait FileIo: Send + Sync {
    /// Persist an explicit approval, normally following a user-selected path.
    fn approve_path(&self, raw_path: &Path) -> Result<(), ServiceError>;

    /// Read a bounded file only when its exact path has been approved.
    fn read_approved(&self, raw_path: &Path, max_bytes: u64) -> Result<Vec<u8>, ServiceError>;

    /// Return a file's last-modified time as Unix milliseconds, only when its
    /// exact path has been approved. Startup recovery uses it to tell an archive
    /// that predates the file on screen from one that holds newer work.
    fn modified_ms(&self, raw_path: &Path) -> Result<u64, ServiceError>;

    /// Return an opaque target only when the normalized path is trusted.
    fn authorize_save_target(&self, raw_path: &Path) -> Result<SaveTarget, ServiceError>;
}

/// Filesystem-backed approval store used by the native application.
#[derive(Debug)]
pub struct LocalFileIo {
    approved_paths: Mutex<Vec<PathBuf>>,
    cache_root: PathBuf,
    persistence_path: PathBuf,
}

impl LocalFileIo {
    /// Open persisted approvals without creating or repairing the persistence
    /// file. Missing persistence means an empty approval set; malformed data
    /// and other read failures are returned as typed service errors.
    pub fn new(
        cache_root: impl AsRef<Path>,
        persistence_path: impl AsRef<Path>,
    ) -> Result<Self, ServiceError> {
        let cache_root = canonical_safe_path(cache_root.as_ref())?;
        let persistence_path = canonical_safe_path(persistence_path.as_ref())?;
        let persisted = match fs::read_to_string(&persistence_path) {
            Ok(contents) => Some(contents),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Err(ServiceError::Io(error)),
        };

        let mut approved_paths: Vec<PathBuf> = Vec::new();
        if let Some(contents) = persisted {
            let paths: Vec<String> = serde_json::from_str(&contents).map_err(|error| {
                ServiceError::Validation(format!("Malformed path approval data: {error}"))
            })?;
            for value in paths {
                let path = PathBuf::from(value);
                if !path.is_absolute() {
                    return Err(ServiceError::Validation(
                        "Persisted approved paths must be absolute".to_owned(),
                    ));
                }
                let path = canonical_safe_path(&path)?;
                if !approved_paths
                    .iter()
                    .any(|approved| same_path(approved, &path))
                {
                    approved_paths.push(path);
                }
            }
        }

        Ok(Self {
            approved_paths: Mutex::new(approved_paths),
            cache_root,
            persistence_path,
        })
    }

    fn persist_approvals(&self, paths: &[PathBuf]) -> Result<(), ServiceError> {
        let parent = self.persistence_path.parent().ok_or_else(|| {
            ServiceError::Validation("Approval persistence path has no parent".to_owned())
        })?;
        fs::create_dir_all(parent).map_err(ServiceError::Io)?;

        let mut values = Vec::with_capacity(paths.len());
        for path in paths {
            let value = path.to_str().ok_or_else(|| {
                ServiceError::Validation(
                    "Approved paths must be representable as UTF-8 for persistence".to_owned(),
                )
            })?;
            values.push(value.to_owned());
        }
        values.sort();
        let bytes = serde_json::to_vec(&values)
            .map_err(|error| ServiceError::Internal(format!("Serialize approvals: {error}")))?;

        let (temp_path, mut file) = create_temp_file(&self.persistence_path)?;
        let write_result = file.write_all(&bytes).and_then(|()| file.sync_all());
        drop(file);
        if let Err(error) = write_result {
            remove_temp_file(&temp_path)?;
            return Err(ServiceError::Io(error));
        }
        if let Err(error) = fs::rename(&temp_path, &self.persistence_path) {
            remove_temp_file(&temp_path)?;
            return Err(ServiceError::Io(error));
        }
        Ok(())
    }
}

impl FileIo for LocalFileIo {
    fn approve_path(&self, raw_path: &Path) -> Result<(), ServiceError> {
        let path = canonical_safe_path(raw_path)?;
        let mut approved = self
            .approved_paths
            .lock()
            .map_err(|_| ServiceError::Internal("Path approval lock was poisoned".to_owned()))?;
        if approved.iter().any(|existing| same_path(existing, &path)) {
            return Ok(());
        }

        let mut next = approved.clone();
        next.push(path);
        self.persist_approvals(&next)?;
        *approved = next;
        Ok(())
    }

    fn read_approved(&self, raw_path: &Path, max_bytes: u64) -> Result<Vec<u8>, ServiceError> {
        let path = canonical_safe_path(raw_path)?;
        {
            let approved = self.approved_paths.lock().map_err(|_| {
                ServiceError::Internal("Path approval lock was poisoned".to_owned())
            })?;
            if !approved.iter().any(|existing| same_path(existing, &path)) {
                return Err(ServiceError::Validation(
                    "Read path has not been explicitly approved".to_owned(),
                ));
            }
        }

        let file = platform_read::open_read_file(&path)?;
        read_bounded_file(file, max_bytes)
    }

    fn modified_ms(&self, raw_path: &Path) -> Result<u64, ServiceError> {
        let path = canonical_safe_path(raw_path)?;
        {
            let approved = self.approved_paths.lock().map_err(|_| {
                ServiceError::Internal("Path approval lock was poisoned".to_owned())
            })?;
            if !approved.iter().any(|existing| same_path(existing, &path)) {
                return Err(ServiceError::Validation(
                    "Timestamp path has not been explicitly approved".to_owned(),
                ));
            }
        }

        let modified = fs::metadata(&path)
            .map_err(ServiceError::Io)?
            .modified()
            .map_err(ServiceError::Io)?;
        modified
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_millis() as u64)
            .map_err(|_| ServiceError::Validation("File timestamp predates the epoch".to_owned()))
    }

    fn authorize_save_target(&self, raw_path: &Path) -> Result<SaveTarget, ServiceError> {
        validate_ptz_extension(raw_path)?;
        let path = canonical_safe_path(raw_path)?;
        let approved = self
            .approved_paths
            .lock()
            .map_err(|_| ServiceError::Internal("Path approval lock was poisoned".to_owned()))?;
        if !is_at_or_below(&path, &self.cache_root)
            && !approved.iter().any(|existing| same_path(existing, &path))
        {
            return Err(ServiceError::Validation(
                "Save path has not been explicitly approved".to_owned(),
            ));
        }
        drop(approved);
        // Keep the resolved parent handle from authorization. The writer then
        // resolves only the file name beneath it, so swapping an ancestor for a
        // symlink after approval cannot redirect a later save.
        let (root_dir, relative) = match (path.parent(), path.file_name()) {
            (Some(parent), Some(name)) if !parent.as_os_str().is_empty() => {
                let dir = Dir::open_ambient_dir(parent, cap_std::ambient_authority())
                    .map_err(ServiceError::Io)?;
                (Some(dir), Some(PathBuf::from(name)))
            }
            _ => (None, None),
        };
        Ok(SaveTarget {
            path,
            root_dir,
            relative,
        })
    }
}

/// Headless `FileIo` whose entire authority is a set of process roots.
///
/// It never reads or writes the UI approval store. A path is usable only when
/// it resolves inside the matching root, so a file existing somewhere on disk
/// is not by itself an approval.
#[derive(Debug)]
pub struct RootFileIo {
    read_roots: Vec<PathBuf>,
    read_dirs: Vec<platform_read::DirectoryHandle>,
    write_roots: Vec<PathBuf>,
    write_dirs: Vec<Dir>,
}

impl RootFileIo {
    pub fn new(read_roots: &[PathBuf], write_roots: &[PathBuf]) -> Result<Self, ServiceError> {
        let read_roots = read_roots
            .iter()
            .map(|root| canonical_safe_path(root))
            .collect::<Result<Vec<_>, _>>()?;
        let write_roots = write_roots
            .iter()
            .map(|root| canonical_safe_path(root))
            .collect::<Result<Vec<_>, _>>()?;
        // Hold a handle per authorized root from construction time. A writer
        // resolves the remaining components beneath this handle, so replacing
        // an ancestor pathname later cannot redirect the write. The handle
        // is identity-checked against the canonical root stat taken just
        // before the open, so an ancestor swapped between canonicalization
        // and the open cannot silently substitute a different directory.
        let write_dirs = write_roots
            .iter()
            .map(|root| -> Result<Dir, ServiceError> {
                let expected = root_identity(root);
                let dir = Dir::open_ambient_dir(root, cap_std::ambient_authority())
                    .map_err(ServiceError::Io)?;
                require_same_root_identity(expected, dir_identity(&dir), root)?;
                // A swap between the pre-open stat and the open is caught
                // above; a swap during the open itself must also settle:
                // the pathname stat taken now must name the same directory.
                require_same_root_identity(dir_identity(&dir), root_identity(root), root)?;
                Ok(dir)
            })
            .collect::<Result<Vec<_>, _>>()?;
        // A reader resolves the path beneath the same kind of retained handle.
        // Without it, a read re-walks the pathname and can land on a directory
        // swapped into the root after startup.
        let read_dirs = read_roots
            .iter()
            .map(
                |root| -> Result<platform_read::DirectoryHandle, ServiceError> {
                    let expected = root_identity(root);
                    let dir = platform_read::open_directory_path(root)?;
                    require_same_root_identity(
                        expected,
                        platform_read::directory_identity(&dir),
                        root,
                    )?;
                    // The traversal itself is the acquisition; a pathname
                    // stat taken after it must still name the acquired
                    // directory, so a swap landing mid-traversal cannot
                    // settle into a handle nobody observed.
                    require_same_root_identity(
                        platform_read::directory_identity(&dir),
                        root_identity(root),
                        root,
                    )?;
                    Ok(dir)
                },
            )
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self {
            read_roots,
            read_dirs,
            write_roots,
            write_dirs,
        })
    }

    /// Resolve a path only when it sits inside a configured read root.
    pub fn authorize_input(&self, raw: &Path) -> Result<PathBuf, ServiceError> {
        let path = canonical_safe_path(raw)?;
        if !self
            .read_roots
            .iter()
            .any(|root| is_at_or_below(&path, root))
        {
            return Err(ServiceError::Validation(
                "Input path is outside the configured read roots".to_owned(),
            ));
        }
        Ok(path)
    }

    /// Resolve a non-PTZ output path only when it sits inside a write root.
    pub fn authorize_output(&self, raw: &Path) -> Result<PathBuf, ServiceError> {
        Ok(self.authorize_output_target(raw)?.path)
    }

    /// Resolve a non-PTZ output path with its trusted root handle attached.
    pub fn authorize_output_target(&self, raw: &Path) -> Result<SaveTarget, ServiceError> {
        let path = canonical_safe_path(raw)?;
        let capability = self
            .write_roots
            .iter()
            .zip(self.write_dirs.iter())
            .find(|(root, _)| is_at_or_below(&path, root))
            .map(|(root, dir)| {
                (
                    dir.try_clone(),
                    path.strip_prefix(root).ok().map(Path::to_path_buf),
                )
            });
        let (root_dir, relative) = match capability {
            Some((Ok(dir), Some(relative))) => (Some(dir), Some(relative)),
            Some((Err(error), _)) => return Err(ServiceError::Io(error)),
            _ => {
                return Err(ServiceError::Validation(
                    "Output path is outside the configured write roots".to_owned(),
                ));
            }
        };
        Ok(SaveTarget {
            path,
            root_dir,
            relative,
        })
    }

    /// The retained read handle for `path` and the path beneath it.
    fn read_capability(&self, path: &Path) -> Option<(&platform_read::DirectoryHandle, PathBuf)> {
        self.read_roots
            .iter()
            .zip(self.read_dirs.iter())
            .find(|(root, _)| is_at_or_below(path, root))
            .and_then(|(root, dir)| {
                path.strip_prefix(root)
                    .ok()
                    .map(|relative| (dir, relative.to_path_buf()))
            })
    }
}

impl FileIo for RootFileIo {
    fn approve_path(&self, _raw_path: &Path) -> Result<(), ServiceError> {
        Err(ServiceError::Validation(
            "The headless adapter does not persist path approvals".to_owned(),
        ))
    }

    fn read_approved(&self, raw_path: &Path, max_bytes: u64) -> Result<Vec<u8>, ServiceError> {
        let path = self.authorize_input(raw_path)?;
        let (dir, relative) = self.read_capability(&path).ok_or_else(|| {
            ServiceError::Validation("Input path is outside the configured read roots".to_owned())
        })?;
        let file = platform_read::open_beneath(dir, &relative)?;
        read_bounded_file(file, max_bytes)
    }

    fn modified_ms(&self, raw_path: &Path) -> Result<u64, ServiceError> {
        let path = self.authorize_input(raw_path)?;
        let modified = fs::metadata(&path)
            .map_err(ServiceError::Io)?
            .modified()
            .map_err(ServiceError::Io)?;
        modified
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_millis() as u64)
            .map_err(|_| ServiceError::Validation("File timestamp predates the epoch".to_owned()))
    }

    fn authorize_save_target(&self, raw_path: &Path) -> Result<SaveTarget, ServiceError> {
        validate_ptz_extension(raw_path)?;
        let path = canonical_safe_path(raw_path)?;
        let capability = self
            .write_roots
            .iter()
            .zip(self.write_dirs.iter())
            .find(|(root, _)| is_at_or_below(&path, root))
            .map(|(root, dir)| {
                (
                    dir.try_clone(),
                    path.strip_prefix(root).ok().map(Path::to_path_buf),
                )
            });
        let (root_dir, relative) = match capability {
            Some((Ok(dir), Some(relative))) => (Some(dir), Some(relative)),
            Some((Err(error), _)) => return Err(ServiceError::Io(error)),
            _ => {
                return Err(ServiceError::Validation(
                    "Save path is outside the configured write roots".to_owned(),
                ));
            }
        };
        Ok(SaveTarget {
            path,
            root_dir,
            relative,
        })
    }
}

/// Identity of the directory `root` names at this instant (Unix only:
/// device + inode). Taken immediately before opening the retained handle
/// so the handle can be checked against the directory validation saw.
fn root_identity(root: &Path) -> Option<(u64, u64)> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        fs::metadata(root)
            .ok()
            .map(|metadata| (metadata.dev(), metadata.ino()))
    }
    #[cfg(not(unix))]
    {
        let _ = root;
        None
    }
}

/// Refuse when both identities are known and differ: the opened handle is
/// not the directory that canonicalization validated.
fn require_same_root_identity(
    expected: Option<(u64, u64)>,
    opened: Option<(u64, u64)>,
    _root: &Path,
) -> Result<(), ServiceError> {
    match (expected, opened) {
        (Some(expected), Some(opened)) if expected != opened => {
            return Err(ServiceError::Validation(
                "Root directory changed during validation".to_owned(),
            ));
        }
        (Some(_), Some(_)) => {}
        // On Unix both lookups are supported; a failed lookup means the
        // binding cannot be verified, so refuse rather than trusting a
        // successfully opened handle. Other platforms keep the fallback.
        #[cfg(unix)]
        _ => {
            return Err(ServiceError::Validation(
                "Root directory identity could not be verified".to_owned(),
            ));
        }
        #[cfg(not(unix))]
        _ => {}
    }
    Ok(())
}

/// Identity of an open directory, stable across a rename or move.
///
/// A pathname can be repointed after startup; the directory identity cannot.
/// A platform that cannot report both parts returns `None`, and callers fall
/// back to the pathname.
pub(crate) fn dir_identity(dir: &Dir) -> Option<(u64, u64)> {
    let metadata = dir.dir_metadata().ok()?;
    #[cfg(unix)]
    {
        use cap_std::fs::MetadataExt;
        Some((metadata.dev(), metadata.ino()))
    }
    // The handle-based volume serial and file index are behind a private
    // cap-primitives trait, so a Windows reservation keeps the pathname check.
    // A directory handle also blocks a rename on Windows, so the move case
    // that motivates the identity key cannot occur there.
    #[cfg(not(unix))]
    {
        let _ = metadata;
        None
    }
}

/// True when `root` still resolves to the directory opened at startup.
///
/// Callers use this before trusting a pathname under a retained handle. A
/// missing or repointed root fails closed; a platform without directory
/// identity keeps the checked pathname.
pub fn root_still_names(root: &Path, dir: &Dir) -> bool {
    let Ok(current) = Dir::open_ambient_dir(root, cap_std::ambient_authority()) else {
        return false;
    };
    match (dir_identity(dir), dir_identity(&current)) {
        (Some(opened), Some(current)) => opened == current,
        // On Unix identity is available; a lookup failure must fail closed
        // rather than trust the pathname that may have been repointed.
        _ => !cfg!(unix),
    }
}

fn read_bounded_file(file: File, max_bytes: u64) -> Result<Vec<u8>, ServiceError> {
    let file_metadata = file.metadata().map_err(ServiceError::Io)?;
    if !file_metadata.is_file() {
        return Err(ServiceError::Validation(
            "Read path must be a regular file".to_owned(),
        ));
    }
    if file_metadata.len() > max_bytes {
        return Err(ServiceError::ResourceLimit(
            "Read exceeds the maximum byte limit".to_owned(),
        ));
    }

    let capacity = usize::try_from(file_metadata.len())
        .map_err(|_| ServiceError::ResourceLimit("Read size does not fit in memory".to_owned()))?;
    let mut bytes = Vec::with_capacity(capacity);
    let mut reader = file.take(max_bytes.saturating_add(1));
    reader.read_to_end(&mut bytes).map_err(ServiceError::Io)?;
    let bytes_read = u64::try_from(bytes.len()).map_err(|_| {
        ServiceError::ResourceLimit("Read size does not fit in file-size range".to_owned())
    })?;
    if bytes_read > max_bytes {
        return Err(ServiceError::ResourceLimit(
            "Read exceeds the maximum byte limit".to_owned(),
        ));
    }
    Ok(bytes)
}

fn validate_ptz_extension(path: &Path) -> Result<(), ServiceError> {
    match path.extension().and_then(|extension| extension.to_str()) {
        Some(extension) if extension.eq_ignore_ascii_case("ptz") => Ok(()),
        _ => Err(ServiceError::Validation(
            "Save path must use the .ptz extension".to_owned(),
        )),
    }
}

/// Lexically normalize and canonicalize the longest existing prefix for both
/// existing and not-yet-created targets. These pathname checks normalize
/// approval identity; read-time race resistance comes only from `platform_read`.
fn canonical_safe_path(raw: &Path) -> Result<PathBuf, ServiceError> {
    if raw.as_os_str().is_empty() || raw.as_os_str().to_string_lossy().contains('\0') {
        return Err(ServiceError::Validation(
            "Path is empty or invalid".to_owned(),
        ));
    }
    let absolute = if raw.is_absolute() {
        raw.to_path_buf()
    } else {
        std::env::current_dir().map_err(ServiceError::Io)?.join(raw)
    };

    let mut lexical = PathBuf::new();
    for component in absolute.components() {
        match component {
            Component::Prefix(_) => lexical.push(component.as_os_str()),
            Component::RootDir => lexical.push(component.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                if lexical.file_name().is_some() {
                    lexical.pop();
                }
            }
            Component::Normal(name) => {
                lexical.push(name);
                match fs::symlink_metadata(&lexical) {
                    Ok(metadata) if metadata.file_type().is_symlink() => {
                        return Err(ServiceError::Validation(
                            "Path contains a symbolic link".to_owned(),
                        ));
                    }
                    Ok(_) => {}
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(error) => return Err(ServiceError::Io(error)),
                }
            }
        }
    }
    canonicalize_existing_prefix(&lexical)
}

fn canonicalize_existing_prefix(path: &Path) -> Result<PathBuf, ServiceError> {
    let mut existing = path.to_path_buf();
    let mut missing = Vec::<OsString>::new();
    loop {
        match fs::symlink_metadata(&existing) {
            Ok(metadata) => {
                if metadata.file_type().is_symlink() {
                    return Err(ServiceError::Validation(
                        "Path contains a symbolic link".to_owned(),
                    ));
                }
                let mut canonical = fs::canonicalize(&existing).map_err(ServiceError::Io)?;
                for component in missing.iter().rev() {
                    canonical.push(component);
                }
                return Ok(canonical);
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                let name = existing.file_name().ok_or_else(|| {
                    ServiceError::Validation("Path has no existing ancestor".to_owned())
                })?;
                missing.push(name.to_os_string());
                if !existing.pop() {
                    return Err(ServiceError::Validation(
                        "Path has no existing ancestor".to_owned(),
                    ));
                }
            }
            Err(error) => return Err(ServiceError::Io(error)),
        }
    }
}

fn same_path(left: &Path, right: &Path) -> bool {
    let mut left = left.components();
    let mut right = right.components();
    loop {
        match (left.next(), right.next()) {
            (None, None) => return true,
            (Some(left), Some(right)) if same_component(left, right) => {}
            _ => return false,
        }
    }
}

fn is_at_or_below(path: &Path, root: &Path) -> bool {
    let mut path_components = path.components();
    for root_component in root.components() {
        match path_components.next() {
            Some(path_component) if same_component(path_component, root_component) => {}
            _ => return false,
        }
    }
    true
}

fn same_component(left: Component<'_>, right: Component<'_>) -> bool {
    #[cfg(windows)]
    {
        let left = left.as_os_str().to_string_lossy();
        let right = right.as_os_str().to_string_lossy();
        left.eq_ignore_ascii_case(right.as_ref())
    }
    #[cfg(not(windows))]
    {
        left == right
    }
}

fn create_temp_file(destination: &Path) -> Result<(PathBuf, File), ServiceError> {
    let parent = destination
        .parent()
        .ok_or_else(|| ServiceError::Validation("Destination path has no parent".to_owned()))?;
    let filename = destination
        .file_name()
        .ok_or_else(|| ServiceError::Validation("Destination path has no file name".to_owned()))?;

    for _ in 0..TEMP_FILE_ATTEMPTS {
        let id = NEXT_TEMP_FILE_ID.fetch_add(1, Ordering::Relaxed);
        let mut temp_name = filename.to_os_string();
        temp_name.push(format!(".{}.{}.tmp", std::process::id(), id));
        let temp_path = parent.join(temp_name);
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp_path)
        {
            Ok(file) => return Ok((temp_path, file)),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(ServiceError::Io(error)),
        }
    }
    Err(ServiceError::ResourceLimit(
        "Could not allocate a unique approval temp file".to_owned(),
    ))
}

fn remove_temp_file(path: &Path) -> Result<(), ServiceError> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(ServiceError::Io(error)),
    }
}

#[cfg(test)]
mod tests;
