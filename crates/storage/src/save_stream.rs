use super::error::ServiceError;
use super::file_io::{SaveTarget, dir_identity};
use super::ptz_limits::{self, ArchiveBudget};
use cap_std::fs::{Dir, OpenOptions};
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock};
use zip::write::{SimpleFileOptions, ZipWriter};

const TEMP_FILE_ATTEMPTS: usize = 16;

static NEXT_TEMP_FILE_ID: AtomicU64 = AtomicU64::new(1);
static NEXT_RESERVATION_ID: AtomicU64 = AtomicU64::new(1);
static NEXT_HANDLE_ID: AtomicU64 = AtomicU64::new(1);
// In-process path exclusion only; cross-process locking is intentionally out of scope.
static REGISTRY: OnceLock<Mutex<Registry>> = OnceLock::new();
// The parent-sync hook is reachable from the app's session tests through the
// `test-hooks` feature; the other two stay internal to this crate's tests.
#[cfg(any(test, feature = "test-hooks"))]
thread_local! {
    // The initializer is already a const block; clippy still reports this
    // macro span, so the allow sits on the declared static.
    #[allow(clippy::missing_const_for_thread_local)]
    static FAIL_PARENT_SYNC: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}
#[cfg(test)]
thread_local! {
    #[allow(clippy::missing_const_for_thread_local)]
    static FAIL_TEMP_REMOVAL: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    #[allow(clippy::missing_const_for_thread_local)]
    static FAIL_DURABILITY_HANDLE: std::cell::Cell<bool> =
        const { std::cell::Cell::new(false) };
}

#[derive(Default)]
struct Registry {
    sessions: HashMap<SaveHandle, Session>,
    active_targets: Vec<Reservation>,
}

/// One active save's reservation of a destination.
///
/// A moved directory keeps its identity but not its pathname, so the
/// reservation keys on the directory identity when the platform reports one.
/// The pathname stays as a fallback for a platform that cannot.
#[derive(Clone, Debug)]
struct Reservation {
    /// Names one session's reservation. Releasing by target would also drop
    /// another session that admitted the same target under a different case
    /// probe result.
    id: u64,
    dir: Option<(u64, u64)>,
    name: PathBuf,
    path: PathBuf,
    case_insensitive: bool,
}

// Bounded per-directory case-sensitivity cache to avoid per-save probe file churn.
const MAX_CASE_CACHE_ENTRIES: usize = 256;
static DIR_CASE_CACHE: OnceLock<Mutex<HashMap<DirCaseKey, bool>>> = OnceLock::new();

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
enum DirCaseKey {
    Identity(u64, u64),
    ParentPath(PathBuf),
}

fn dir_case_key(dir_id: Option<(u64, u64)>, path: &Path) -> DirCaseKey {
    match dir_id {
        Some((dev, ino)) => DirCaseKey::Identity(dev, ino),
        None => DirCaseKey::ParentPath(path.parent().unwrap_or(path).to_path_buf()),
    }
}

impl Reservation {
    fn new(dir: &Dir, name: &Path, path: &Path) -> Self {
        let dir_id = dir_identity(dir);
        Self {
            id: NEXT_RESERVATION_ID.fetch_add(1, Ordering::Relaxed),
            dir: dir_id,
            name: name.to_path_buf(),
            path: path.to_path_buf(),
            case_insensitive: dir_ignores_case_cached(dir, dir_case_key(dir_id, path)),
        }
    }

    fn conflicts_with(&self, other: &Self) -> bool {
        match (self.dir, other.dir) {
            (Some(left), Some(right)) => {
                left == right && same_name(&self.name, &other.name, self.case_insensitive)
            }
            _ => same_path(&self.path, &other.path, self.case_insensitive),
        }
    }
}

/// True when two entries with these names would resolve to one entry. The
/// volume decides: `Draft.ptz` and `draft.ptz` are one file on a
/// case-insensitive volume, the macOS default, and two files on a
/// case-sensitive one.
fn same_name(left: &Path, right: &Path, case_insensitive: bool) -> bool {
    if case_insensitive {
        // Lowercase folding is Unicode-aware, so É.ptz and é.ptz are one
        // entry. It does not normalize Unicode; canonically equivalent
        // spellings remain a limit.
        folded_for_case(left) == folded_for_case(right)
    } else {
        left == right
    }
}

fn folded_for_case(path: &Path) -> String {
    path.to_string_lossy().to_lowercase()
}

/// Probe the directory with a mixed-case file and ask whether the other
/// spelling reads back the same token. The directory decides, so the
/// per-directory case-sensitive setting Windows supports is honored too.
/// A directory that cannot hold the probe cannot hold the save either, so it
/// reports case-insensitive and two case variants conflict instead of
/// overwriting each other.
fn dir_ignores_case_cached(dir: &Dir, key: DirCaseKey) -> bool {
    let cache = DIR_CASE_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(&cached) = cache
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(&key)
    {
        return cached;
    }
    let ignores_case = dir_ignores_case(dir);
    let mut guard = cache
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if guard.len() >= MAX_CASE_CACHE_ENTRIES {
        guard.clear();
    }
    guard.insert(key, ignores_case);
    ignores_case
}

fn dir_ignores_case(dir: &Dir) -> bool {
    // Exclusive creation: a file that already has a probe name is never
    // truncated or deleted by this probe.
    let (written, flipped, token, mut probe) = loop {
        let id = NEXT_TEMP_FILE_ID.fetch_add(1, Ordering::Relaxed);
        let written = format!(".photrez-case-probe-{id}");
        match dir.open_with(&written, OpenOptions::new().write(true).create_new(true)) {
            Ok(probe) => {
                break (
                    written,
                    format!(".PHOTREZ-CASE-PROBE-{id}"),
                    format!("probe-{}-{id}", std::process::id()),
                    probe,
                );
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            // A directory that cannot hold the probe cannot hold the save
            // either; report case-insensitive so two variants conflict
            // instead of overwriting each other.
            Err(_) => return true,
        }
    };
    if probe.write_all(token.as_bytes()).is_err() {
        let _ = dir.remove_file(&written);
        return true;
    }
    drop(probe);
    // The flipped spelling must resolve to this probe. A case-sensitive
    // directory can already hold a file with that name, and its content
    // differs from the token.
    let ignores_case = dir
        .read(&flipped)
        .is_ok_and(|contents| contents == token.as_bytes());
    let _ = dir.remove_file(&written);
    ignores_case
}

enum SessionState {
    Writing(Box<ZipWriter<File>>),
    Finalizing,
    CleanupOnly,
}

struct Session {
    state: SessionState,
    mode: PublishMode,
    dir: Dir,
    root_dir: Option<Dir>,
    root_relative: PathBuf,
    temp_name: PathBuf,
    final_name: PathBuf,
    reservation: Reservation,
    layer_ids: HashSet<String>,
    mask_ids: HashSet<String>,
    budget: ArchiveBudget,
    #[cfg(test)]
    fail_finalize_sync: bool,
    #[cfg(test)]
    fail_remove_attempts: usize,
}

/// How the finished temp file reaches its destination.
#[derive(Clone, Copy)]
pub enum PublishMode {
    /// The app's existing behavior: replace an existing regular file.
    Replace,
    /// Agent writes: fail when the destination already exists.
    NoReplace,
}

/// Incremental PTZ archive writer.
pub struct SaveStream;

/// Opaque identifier for an active save session.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct SaveHandle(u64);

impl SaveStream {
    pub fn begin(
        &self,
        target: SaveTarget,
        document_json: &[u8],
    ) -> Result<SaveHandle, ServiceError> {
        self.begin_with_mode(target, document_json, PublishMode::Replace)
    }

    pub fn begin_no_replace(
        &self,
        target: SaveTarget,
        document_json: &[u8],
    ) -> Result<SaveHandle, ServiceError> {
        self.begin_with_mode(target, document_json, PublishMode::NoReplace)
    }

    fn begin_with_mode(
        &self,
        target: SaveTarget,
        document_json: &[u8],
        mode: PublishMode,
    ) -> Result<SaveHandle, ServiceError> {
        let mut budget = ArchiveBudget::new();
        let document_size = u64::try_from(document_json.len())
            .map_err(|_| ServiceError::ResourceLimit("document size overflow".into()))?;
        budget.reserve_document_json(document_size)?;

        let final_path = target.as_path().to_path_buf();
        if verbatim_segment_is_unstable(&final_path) {
            return Err(ServiceError::Validation(
                "verbatim save path has a segment ending in '.' or space that Win32 would resolve to a different file"
                    .into(),
            ));
        }
        ensure_target_replaceable(&final_path)?;
        // Bind the destination directory before reserving it. Two pathnames
        // can name one directory after a move, so the reservation uses the
        // bound identity instead of the pathname.
        let session_root = target
            .capability()
            .map(
                |(root_dir, relative)| -> Result<(Dir, PathBuf), ServiceError> {
                    Ok((
                        root_dir.try_clone().map_err(ServiceError::Io)?,
                        relative.to_path_buf(),
                    ))
                },
            )
            .transpose()?;
        let (dir, final_name) = open_authorized_dir(&final_path, target.capability())?;
        let reservation = Reservation::new(&dir, &final_name, &final_path);
        {
            let mut registry = registry();
            if registry
                .active_targets
                .iter()
                .any(|active| active.conflicts_with(&reservation))
            {
                return Err(ServiceError::Conflict(
                    "A save session already uses this target".into(),
                ));
            }
            registry.active_targets.push(reservation.clone());
        }

        let setup = (|| {
            let (temp_name, file) = create_temp_file(&dir, &final_name)?;
            let mut writer = ZipWriter::new(file);
            let write_result = writer
                .start_file("document.json", file_options())
                .map_err(map_zip_error)
                .and_then(|()| writer.write_all(document_json).map_err(ServiceError::Io));
            if let Err(error) = write_result {
                drop(writer);
                return match dir.remove_file(&temp_name) {
                    Ok(()) => Err(error),
                    Err(cleanup_error) => Err(ServiceError::Io(cleanup_error)),
                };
            }
            Ok((temp_name, writer))
        })();

        let (temp_name, writer) = match setup {
            Ok(setup) => setup,
            Err(error) => {
                release_reservation(&reservation);
                return Err(error);
            }
        };

        let mut registry = registry();
        let handle = loop {
            let handle = SaveHandle(NEXT_HANDLE_ID.fetch_add(1, Ordering::Relaxed));
            if !registry.sessions.contains_key(&handle) {
                break handle;
            }
        };
        let (session_root_dir, session_root_relative) = session_root
            .map_or((None, PathBuf::new()), |(dir, relative)| {
                (Some(dir), relative)
            });
        registry.sessions.insert(
            handle,
            Session {
                state: SessionState::Writing(Box::new(writer)),
                mode,
                dir,
                root_dir: session_root_dir,
                root_relative: session_root_relative,
                temp_name,
                final_name,
                reservation,
                layer_ids: HashSet::new(),
                mask_ids: HashSet::new(),
                budget,
                #[cfg(test)]
                fail_finalize_sync: false,
                #[cfg(test)]
                fail_remove_attempts: 0,
            },
        );
        Ok(handle)
    }

    pub fn write_layer(
        &self,
        handle: SaveHandle,
        layer_id: &str,
        png_bytes: &[u8],
    ) -> Result<(), ServiceError> {
        ptz_limits::validate_layer_id(layer_id)?;

        let mut registry = registry();
        let zip_result = {
            let session = registry
                .sessions
                .get_mut(&handle)
                .ok_or_else(|| ServiceError::Conflict("Save session is not active".into()))?;
            if !matches!(session.state, SessionState::Writing(_)) {
                return Err(ServiceError::Conflict(
                    "Save session is finalizing or requires cancellation".into(),
                ));
            }
            if session.layer_ids.contains(layer_id) {
                return Err(ServiceError::Validation(
                    "Layer IDs must be unique within a save".into(),
                ));
            }
            if !png_bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
                return Err(ServiceError::Validation("Layer data is not a PNG".into()));
            }
            let dimensions = photrez_core::pixel::export::png_dimensions(png_bytes)
                .map_err(|error| ServiceError::Validation(format!("Invalid PNG: {error}")))?;
            let encoded_size = u64::try_from(png_bytes.len())
                .map_err(|_| ServiceError::ResourceLimit("PNG size overflow".into()))?;
            session.budget.reserve_layer(
                layer_id,
                u64::from(dimensions.width()),
                u64::from(dimensions.height()),
                encoded_size,
            )?;

            let entry_name = format!("layers/{layer_id}.png");
            let result = match &mut session.state {
                SessionState::Writing(writer) => writer
                    .start_file(entry_name, file_options())
                    .map_err(map_zip_error)
                    .and_then(|()| writer.write_all(png_bytes).map_err(ServiceError::Io)),
                SessionState::Finalizing | SessionState::CleanupOnly => {
                    return Err(ServiceError::Conflict(
                        "Save session is finalizing or requires cancellation".into(),
                    ));
                }
            };
            if result.is_ok() {
                session.layer_ids.insert(layer_id.to_owned());
            }
            result
        };

        if let Err(error) = zip_result {
            return match abort_session(&mut registry, handle) {
                Ok(()) => Err(error),
                Err(cleanup_error) => Err(cleanup_error),
            };
        }
        Ok(())
    }

    pub fn write_mask(
        &self,
        handle: SaveHandle,
        layer_id: &str,
        png_bytes: &[u8],
    ) -> Result<(), ServiceError> {
        ptz_limits::validate_layer_id(layer_id)?;

        let mut registry = registry();
        let zip_result = {
            let session = registry
                .sessions
                .get_mut(&handle)
                .ok_or_else(|| ServiceError::Conflict("Save session is not active".into()))?;
            if !matches!(session.state, SessionState::Writing(_)) {
                return Err(ServiceError::Conflict(
                    "Save session is finalizing or requires cancellation".into(),
                ));
            }
            if session.mask_ids.contains(layer_id) {
                return Err(ServiceError::Validation(
                    "Mask layer IDs must be unique within a save".into(),
                ));
            }
            if !png_bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
                return Err(ServiceError::Validation("Mask data is not a PNG".into()));
            }
            let dimensions = photrez_core::pixel::export::png_dimensions(png_bytes)
                .map_err(|error| ServiceError::Validation(format!("Invalid mask PNG: {error}")))?;
            let encoded_size = u64::try_from(png_bytes.len())
                .map_err(|_| ServiceError::ResourceLimit("Mask PNG size overflow".into()))?;
            session.budget.reserve_mask(
                layer_id,
                u64::from(dimensions.width()),
                u64::from(dimensions.height()),
                encoded_size,
            )?;

            let entry_name = format!("masks/{layer_id}.png");
            let result = match &mut session.state {
                SessionState::Writing(writer) => writer
                    .start_file(entry_name, file_options())
                    .map_err(map_zip_error)
                    .and_then(|()| writer.write_all(png_bytes).map_err(ServiceError::Io)),
                SessionState::Finalizing | SessionState::CleanupOnly => {
                    return Err(ServiceError::Conflict(
                        "Save session is finalizing or requires cancellation".into(),
                    ));
                }
            };
            if result.is_ok() {
                session.mask_ids.insert(layer_id.to_owned());
            }
            result
        };

        if let Err(error) = zip_result {
            return match abort_session(&mut registry, handle) {
                Ok(()) => Err(error),
                Err(cleanup_error) => Err(cleanup_error),
            };
        }
        Ok(())
    }

    pub fn end(&self, handle: SaveHandle) -> Result<(), ServiceError> {
        let (
            writer,
            dir,
            root_dir,
            root_relative,
            temp_name,
            final_name,
            reservation,
            fail_sync,
            mode,
        ) = {
            let mut registry = registry();
            let session = registry
                .sessions
                .get_mut(&handle)
                .ok_or_else(|| ServiceError::Conflict("Save session is not active".into()))?;
            let dir = session.dir.try_clone().map_err(ServiceError::Io)?;
            // Clone the root handle before taking the writer: a clone
            // failure must leave the session in Writing so the caller can
            // still cancel, not stranded in Finalizing.
            let root_dir = session
                .root_dir
                .as_ref()
                .map(|root| root.try_clone())
                .transpose()
                .map_err(ServiceError::Io)?;
            let writer = match std::mem::replace(&mut session.state, SessionState::Finalizing) {
                SessionState::Writing(writer) => writer,
                state @ (SessionState::Finalizing | SessionState::CleanupOnly) => {
                    session.state = state;
                    return Err(ServiceError::Conflict(
                        "Save session is already finalizing or requires cancellation".into(),
                    ));
                }
            };
            #[cfg(test)]
            let fail_sync = std::mem::replace(&mut session.fail_finalize_sync, false);
            #[cfg(not(test))]
            let fail_sync = false;
            (
                writer,
                dir,
                root_dir,
                session.root_relative.clone(),
                session.temp_name.clone(),
                session.final_name.clone(),
                session.reservation.clone(),
                fail_sync,
                session.mode,
            )
        };

        match finalize_to_disk(
            *writer,
            &dir,
            &temp_name,
            &final_name,
            &reservation.path,
            fail_sync,
            mode,
            root_dir
                .as_ref()
                .map(|root| (root, root_relative.as_path())),
        ) {
            Ok(()) => {
                let mut registry = registry();
                registry.sessions.remove(&handle);
                release_reservation_from_registry(&mut registry, &reservation);
                Ok(())
            }
            Err(error) => {
                if let Some(session) = registry().sessions.get_mut(&handle) {
                    session.state = SessionState::CleanupOnly;
                }
                Err(error)
            }
        }
    }

    pub fn cancel(&self, handle: SaveHandle) -> Result<(), ServiceError> {
        let mut registry = registry();
        let mut cleanup_error = None;
        let reservation = {
            let session = registry
                .sessions
                .get_mut(&handle)
                .ok_or_else(|| ServiceError::Conflict("Save session is not active".into()))?;
            match std::mem::replace(&mut session.state, SessionState::CleanupOnly) {
                SessionState::Writing(writer) => drop(writer),
                SessionState::CleanupOnly => {}
                SessionState::Finalizing => {
                    session.state = SessionState::Finalizing;
                    return Err(ServiceError::Conflict(
                        "Save session is still finalizing".into(),
                    ));
                }
            }
            // A failed temp removal still ends the session: keeping the
            // reservation would block every later save to the same target.
            if let Err(error) = remove_session_temp_file(session) {
                cleanup_error = Some(error);
            }
            session.reservation.clone()
        };
        registry.sessions.remove(&handle);
        release_reservation_from_registry(&mut registry, &reservation);
        match cleanup_error {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }
}

fn registry() -> MutexGuard<'static, Registry> {
    REGISTRY
        .get_or_init(|| Mutex::new(Registry::default()))
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn file_options() -> SimpleFileOptions {
    SimpleFileOptions::DEFAULT
        .compression_method(zip::CompressionMethod::Deflated)
        .compression_level(Some(6))
        .system(zip::System::Dos)
        .external_attributes(0o600 << 16)
}

/// Open the authorized parent once and keep a handle to it. Every later write
/// stays relative to this handle, so a swapped pathname cannot redirect it.
fn open_authorized_dir(
    path: &Path,
    capability: Option<(&Dir, &Path)>,
) -> Result<(Dir, PathBuf), ServiceError> {
    let name = path
        .file_name()
        .ok_or_else(|| ServiceError::Validation("Destination path has no file name".into()))?;
    if let Some((root_dir, relative)) = capability {
        // The destination name must come from the authorized relative path.
        // When the caller targets the write root itself, `relative` is empty:
        // refuse it instead of opening "." and naming the file after the root.
        let relative_name = relative
            .file_name()
            .ok_or_else(|| ServiceError::Validation("Destination path has no file name".into()))?;
        // The root handle was opened while the root was being authorized.
        // Every remaining component is resolved beneath it, so replacing an
        // ancestor pathname with a symlink cannot redirect the write.
        let parent = relative
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let dir = root_dir.open_dir(parent).map_err(ServiceError::Io)?;
        return Ok((dir, PathBuf::from(relative_name)));
    }
    // Approval canonicalizes the path before it reaches this branch, so a
    // symlink chosen by the user is already resolved. Resolve the parent
    // through its grandparent: a symlink swapped in after approval is then
    // refused, matching the capability branch's confinement.
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let (anchor, parent_name) = match parent.parent() {
        Some(anchor) if !anchor.as_os_str().is_empty() => (anchor, parent.file_name()),
        _ => (parent, None),
    };
    let anchor_dir =
        Dir::open_ambient_dir(anchor, cap_std::ambient_authority()).map_err(ServiceError::Io)?;
    let dir = match parent_name {
        Some(name) => anchor_dir.open_dir(name).map_err(ServiceError::Io)?,
        None => anchor_dir,
    };
    Ok((dir, PathBuf::from(name)))
}

fn create_temp_file(dir: &Dir, final_name: &Path) -> Result<(PathBuf, File), ServiceError> {
    for _ in 0..TEMP_FILE_ATTEMPTS {
        let id = NEXT_TEMP_FILE_ID.fetch_add(1, Ordering::Relaxed);
        let mut temp_name = final_name.as_os_str().to_os_string();
        temp_name.push(format!(".{}.{}.tmp", std::process::id(), id));
        let temp_name = PathBuf::from(temp_name);
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        match dir.open_with(&temp_name, &options) {
            Ok(file) => return Ok((temp_name, file.into_std())),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(ServiceError::Io(error)),
        }
    }
    Err(ServiceError::ResourceLimit(
        "Could not allocate a unique save temp file".into(),
    ))
}

fn ensure_target_replaceable(path: &Path) -> Result<(), ServiceError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => Err(ServiceError::Validation(
            "Save target must not be a symbolic link".into(),
        )),
        Ok(metadata) if metadata.is_file() => Ok(()),
        Ok(_) => Err(ServiceError::Validation(
            "Existing save target must be a regular file".into(),
        )),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(ServiceError::Io(error)),
    }
}

/// Repeat the replace check through the bound directory handle. The pathname
/// can point at a recreated directory after the original was moved, while the
/// rename lands in the directory this handle keeps.
fn ensure_bound_target_replaceable(dir: &Dir, name: &Path) -> Result<(), ServiceError> {
    match dir.symlink_metadata(name) {
        Ok(metadata) if metadata.file_type().is_symlink() => Err(ServiceError::Validation(
            "Save target must not be a symbolic link".into(),
        )),
        Ok(metadata) if metadata.is_file() => Ok(()),
        Ok(_) => Err(ServiceError::Validation(
            "Existing save target must be a regular file".into(),
        )),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(ServiceError::Io(error)),
    }
}

fn remove_temp_file(dir: &Dir, name: &Path) -> Result<(), ServiceError> {
    match dir.remove_file(name) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(ServiceError::Io(error)),
    }
}

fn abort_session(registry: &mut Registry, handle: SaveHandle) -> Result<(), ServiceError> {
    let mut cleanup_error = None;
    let reservation = {
        let session = registry
            .sessions
            .get_mut(&handle)
            .ok_or_else(|| ServiceError::Conflict("Save session is not active".into()))?;
        match std::mem::replace(&mut session.state, SessionState::CleanupOnly) {
            SessionState::Writing(writer) => drop(writer),
            SessionState::CleanupOnly => {}
            SessionState::Finalizing => {
                session.state = SessionState::Finalizing;
                return Err(ServiceError::Conflict(
                    "Save session is still finalizing".into(),
                ));
            }
        }
        // Report the cleanup failure, but always release the reservation.
        if let Err(error) = remove_session_temp_file(session) {
            cleanup_error = Some(error);
        }
        session.reservation.clone()
    };
    registry.sessions.remove(&handle);
    release_reservation_from_registry(registry, &reservation);
    match cleanup_error {
        Some(error) => Err(error),
        None => Ok(()),
    }
}

fn remove_session_temp_file(session: &mut Session) -> Result<(), ServiceError> {
    #[cfg(test)]
    if FAIL_TEMP_REMOVAL.with(|flag| flag.replace(false)) {
        return Err(ServiceError::Io(std::io::Error::other(
            "injected temp file removal failure",
        )));
    }
    #[cfg(test)]
    if session.fail_remove_attempts > 0 {
        session.fail_remove_attempts -= 1;
        return Err(ServiceError::Io(std::io::Error::other(
            "injected temp file removal failure",
        )));
    }
    remove_temp_file(&session.dir, &session.temp_name)
}

/// Inject one temp-removal failure. A caller in another module needs this to
/// prove that a published result survives the cleanup attempt.
#[cfg(test)]
pub fn fail_next_temp_removal(handle: SaveHandle) {
    registry()
        .sessions
        .get_mut(&handle)
        .expect("save session exists")
        .fail_remove_attempts = 1;
}

/// Inject one temp-removal failure for the next session that cleans up. The
/// save path owns its handle, so a caller outside this module cannot name it.
#[cfg(test)]
pub fn fail_next_temp_removal_on_any_session() {
    FAIL_TEMP_REMOVAL.with(|flag| flag.set(true));
}

/// Inject one post-publication directory-sync failure.
#[cfg(any(test, feature = "test-hooks"))]
pub fn fail_next_parent_sync() {
    FAIL_PARENT_SYNC.with(|flag| flag.set(true));
}

/// True when the retained parent handle still names the directory that
/// `relative`'s parent resolves to beneath the approved root right now.
/// Write authority is containment-based: a destination directory renamed
/// out of the root mid-save must not receive the publication. Platforms
/// without directory identity keep the handle-only behavior.
fn parent_still_beneath_root(root_dir: &Dir, relative: &Path, parent_dir: &Dir) -> bool {
    let Some(identity) = dir_identity(parent_dir) else {
        return true;
    };
    let parent_rel = relative
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    match root_dir.open_dir(parent_rel) {
        Ok(fresh) => dir_identity(&fresh) == Some(identity),
        Err(_) => false,
    }
}

#[allow(clippy::too_many_arguments)]
fn finalize_to_disk(
    writer: ZipWriter<File>,
    dir: &Dir,
    temp_name: &Path,
    final_name: &Path,
    reported_path: &Path,
    fail_sync: bool,
    mode: PublishMode,
    containment: Option<(&Dir, &Path)>,
) -> Result<(), ServiceError> {
    let file = writer.finish().map_err(map_zip_error)?;
    let opened_identity = opened_file_identity(&file);
    if fail_sync {
        drop(file);
        return Err(ServiceError::Io(std::io::Error::other(
            "injected finalize sync failure",
        )));
    }
    file.sync_all().map_err(ServiceError::Io)?;
    drop(file);
    // Capture this save's file identity before publication, so the receipt
    // check compares the reported path against the temp file this save
    // wrote, not whatever later occupies the destination name. The opened
    // file's identity is authoritative; rereading the temp pathname could
    // briefly miss (or name a replacement) and misreport a good publish.
    let published_identity = match opened_identity {
        Some(identity) => Some(identity),
        None if cfg!(unix) => {
            return Err(ServiceError::Io(std::io::Error::other(
                "could not verify temporary file identity",
            )));
        }
        None => temp_file_identity(dir, temp_name),
    };
    // Containment is rechecked at publication time, before anything is
    // written at the destination: the retained parent handle alone would
    // happily publish into a directory renamed out of the approved root.
    if let Some((root_dir, relative)) = containment
        && !parent_still_beneath_root(root_dir, relative, dir)
    {
        return Err(ServiceError::Conflict(
            "Destination directory is no longer beneath the approved root".to_owned(),
        ));
    }
    // Derive the durability target from the bound directory handle.
    let parent_dir = durability_handle(dir);
    match mode {
        PublishMode::Replace => {
            ensure_bound_target_replaceable(dir, final_name)?;
            if !temp_still_names(dir, temp_name, opened_identity) {
                return Err(ServiceError::Conflict(
                    "Temporary save file changed before publication".to_owned(),
                ));
            }
            dir.rename(temp_name, dir, final_name)
                .map_err(ServiceError::Io)?;
        }
        PublishMode::NoReplace => {
            publish_no_replace(dir, temp_name, final_name, opened_identity)?;
        }
    }
    // The published name is live; flush it after the link or rename so a crash
    // keeps the directory entry. A failure here is post-publication, not a
    // write that never happened.
    finish_publication(parent_dir, published_identity, reported_path)
}

/// Flush the directory after publication and confirm the reported path
/// still names this save's file. A confirmed path with a failed flush is
/// `Published` (the caller may record it and warn); a path that no longer
/// names the published file is `PublishedUnconfirmed`.
fn finish_publication(
    parent_dir: Result<Option<File>, ServiceError>,
    published_identity: Option<(u64, u64)>,
    reported_path: &Path,
) -> Result<(), ServiceError> {
    let warning = match parent_dir {
        Ok(Some(file)) => match sync_parent(Some(&file)) {
            Ok(()) => None,
            Err(ServiceError::Published(message)) => Some(message),
            Err(error) => return Err(error),
        },
        Ok(None) => match sync_parent(None) {
            Ok(()) => None,
            Err(ServiceError::Published(message)) => Some(message),
            Err(error) => return Err(error),
        },
        Err(ServiceError::Published(message)) => Some(message),
        Err(error) => return Err(error),
    };
    if !reported_names_published(reported_path, published_identity) {
        let also = warning
            .map(|message| format!("; durability also failed: {message}"))
            .unwrap_or_default();
        return Err(ServiceError::PublishedUnconfirmed(format!(
            "published file cannot be reported at {}: the destination directory moved during the save{also}",
            reported_path.display()
        )));
    }
    match warning {
        None => Ok(()),
        Some(message) => Err(ServiceError::Published(message)),
    }
}

/// Identity (device, inode) of the temp file this save wrote, captured
/// before publication. `None` on platforms without identity reporting,
/// where the retained handle also blocks the rename itself.
fn temp_file_identity(dir: &Dir, temp_name: &Path) -> Option<(u64, u64)> {
    #[cfg(unix)]
    {
        use cap_std::fs::MetadataExt as _;
        dir.symlink_metadata(temp_name)
            .ok()
            .map(|metadata| (metadata.dev(), metadata.ino()))
    }
    #[cfg(not(unix))]
    {
        let _ = (dir, temp_name);
        None
    }
}

/// Identity captured from the still-open temp file handle itself, before
/// the handle is dropped. The pathname identity above can be repointed by
/// another writer between close and publication; this one cannot.
fn opened_file_identity(file: &File) -> Option<(u64, u64)> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        file.metadata()
            .ok()
            .map(|metadata| (metadata.dev(), metadata.ino()))
    }
    #[cfg(not(unix))]
    {
        let _ = file;
        None
    }
}

/// True when `temp_name` under `dir` still names the file with `identity`.
/// A missing identity (platforms without reporting) keeps the pathname
/// behavior; a present identity that no longer matches refuses.
fn temp_still_names(dir: &Dir, temp_name: &Path, identity: Option<(u64, u64)>) -> bool {
    match identity {
        Some(identity) => temp_file_identity(dir, temp_name) == Some(identity),
        None => true,
    }
}

/// True when `reported` still names the file with `identity`. A directory
/// moved during the save keeps its identity but not its pathname, so the
/// reported path can come to name a different directory's file (or
/// nothing). On Windows the open handle blocks the rename itself, so the
/// pathname stands without an identity check.
fn reported_names_published(reported: &Path, identity: Option<(u64, u64)>) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        match identity {
            Some(identity) => std::fs::metadata(reported)
                .is_ok_and(|metadata| (metadata.dev(), metadata.ino()) == identity),
            None => false,
        }
    }
    #[cfg(not(unix))]
    {
        let _ = (reported, identity);
        true
    }
}

/// Publish a completed temp file without replacing anything at the destination.
///
/// Both names are resolved through the open directory handle, so the link
/// cannot land in a directory swapped in after authorization. `create_new`
/// semantics make a concurrent claimant fail. Filesystems without hard links
/// refuse the write instead of falling back to replace.
pub fn publish_no_replace(
    dir: &Dir,
    temp_name: &Path,
    final_name: &Path,
    expected_identity: Option<(u64, u64)>,
) -> Result<bool, ServiceError> {
    match dir.symlink_metadata(final_name) {
        Ok(_) => {
            return Err(ServiceError::Conflict(
                "Destination already exists".to_owned(),
            ));
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(ServiceError::Io(error)),
    }
    // Bind the link source to the file this save opened: the temp pathname
    // alone could have been repointed by another writer after close.
    if !temp_still_names(dir, temp_name, expected_identity) {
        return Err(ServiceError::Conflict(
            "Temporary save file changed before publication".to_owned(),
        ));
    }
    dir.hard_link(temp_name, dir, final_name)
        .map_err(|error| match error.kind() {
            std::io::ErrorKind::AlreadyExists => {
                ServiceError::Conflict("Destination already exists".to_owned())
            }
            _ => ServiceError::Io(error),
        })?;
    // The destination is live once the link exists. A failed temp cleanup must
    // not turn a successful publication into a reported write failure.
    let _ = dir.remove_file(temp_name);
    // False means the linked name no longer carries this save's file; the
    // caller still runs finish_publication so the directory flush is
    // attempted and the outcome reported unconfirmed, instead of
    // returning here before finalization. The pre-link identity check
    // above is what prevents publishing a wrong source.
    Ok(temp_still_names(dir, final_name, expected_identity))
}

/// Write one authorized file through a directory-handle-scoped temp file.
pub fn write_file_atomic(
    target: &SaveTarget,
    bytes: &[u8],
    no_replace: bool,
) -> Result<(), ServiceError> {
    write_file_atomic_inner(target.as_path(), target.capability(), bytes, no_replace)
}

/// Same write for callers that only hold a path, such as the GUI export dialog.
pub fn write_file_atomic_path(
    path: &Path,
    bytes: &[u8],
    no_replace: bool,
) -> Result<(), ServiceError> {
    write_file_atomic_inner(path, None, bytes, no_replace)
}

fn write_file_atomic_inner(
    path: &Path,
    capability: Option<(&Dir, &Path)>,
    bytes: &[u8],
    no_replace: bool,
) -> Result<(), ServiceError> {
    if verbatim_segment_is_unstable(path) {
        return Err(ServiceError::Validation(
            "verbatim save path has a segment ending in '.' or space that Win32 would resolve to a different file"
                .into(),
        ));
    }
    let (dir, final_name) = open_authorized_dir(path, capability)?;
    let (temp_name, mut file) = create_temp_file(&dir, &final_name)?;
    let write_result = file.write_all(bytes).and_then(|()| file.sync_all());
    let opened_identity = opened_file_identity(&file);
    drop(file);
    if let Err(error) = write_result {
        let _ = dir.remove_file(&temp_name);
        return Err(ServiceError::Io(error));
    }
    // Derive the durability target from the handle that owns the temp file.
    // A directory that grants write and search but not read cannot be reopened;
    // publication still proceeds, and the flush failure is then reported as
    // post-publication instead of skipped silently.
    let published_identity = match opened_identity {
        Some(identity) => Some(identity),
        None if cfg!(unix) => {
            return Err(ServiceError::Io(std::io::Error::other(
                "could not verify temporary file identity",
            )));
        }
        None => temp_file_identity(&dir, &temp_name),
    };
    // Same publication-time containment recheck as the streaming path.
    if let Some((root_dir, relative)) = capability
        && !parent_still_beneath_root(root_dir, relative, &dir)
    {
        let _ = dir.remove_file(&temp_name);
        return Err(ServiceError::Conflict(
            "Destination directory is no longer beneath the approved root".to_owned(),
        ));
    }
    let parent_dir = durability_handle(&dir);
    let publish = if no_replace {
        publish_no_replace(&dir, &temp_name, &final_name, opened_identity).map(|_| ())
    } else if !temp_still_names(&dir, &temp_name, opened_identity) {
        Err(ServiceError::Conflict(
            "Temporary save file changed before publication".to_owned(),
        ))
    } else {
        dir.rename(&temp_name, &dir, &final_name)
            .map_err(ServiceError::Io)
    };
    if let Err(error) = publish {
        let _ = dir.remove_file(&temp_name);
        return Err(error);
    }
    // Durability follows publication: a crash here must keep the destination
    // entry, and a sync failure is reported as post-publication.
    finish_publication(parent_dir, published_identity, path)
}

/// True when `path` is a verbatim (`\\?\`) path with a segment ending in
/// '.' or a space. Publication through the root handle lands in the
/// literal segment, but Win32 normalization would resolve the reported
/// string to a different name, so the save is refused instead. Ordinary
/// drive and UNC paths are unaffected.
#[cfg(windows)]
fn verbatim_segment_is_unstable(path: &Path) -> bool {
    use std::path::Component;
    let mut verbatim = false;
    for component in path.components() {
        match component {
            Component::Prefix(prefix) => {
                verbatim = prefix.as_os_str().to_string_lossy().starts_with(r"\\?\");
            }
            Component::Normal(name) if verbatim => {
                let name = name.to_string_lossy();
                if name.ends_with('.') || name.ends_with(' ') {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}

#[cfg(not(windows))]
fn verbatim_segment_is_unstable(_path: &Path) -> bool {
    false
}

fn release_reservation(reservation: &Reservation) {
    release_reservation_from_registry(&mut registry(), reservation);
}

/// Release only this session's reservation. Comparing targets would also drop
/// another session that reserved the same entry under a different case probe
/// result, while it is still writing.
fn release_reservation_from_registry(registry: &mut Registry, reservation: &Reservation) {
    registry
        .active_targets
        .retain(|active| active.id != reservation.id);
}

fn same_path(left: &Path, right: &Path, case_insensitive: bool) -> bool {
    if case_insensitive {
        folded_for_case(left) == folded_for_case(right)
    } else {
        left == right
    }
}

fn sync_parent(directory: Option<&File>) -> Result<(), ServiceError> {
    // The published name is already live, so a sync failure is reported as
    // post-publication instead of a write that never landed.
    #[cfg(any(test, feature = "test-hooks"))]
    if FAIL_PARENT_SYNC.with(|flag| flag.replace(false)) {
        return Err(ServiceError::Published(
            "the directory sync was injected to fail".to_owned(),
        ));
    }
    #[cfg(unix)]
    if let Some(directory) = directory {
        directory.sync_all().map_err(|error| {
            ServiceError::Published(format!("could not sync its directory: {error}"))
        })?;
    }
    #[cfg(not(unix))]
    let _ = directory;
    Ok(())
}

/// Derive the durability handle from the retained directory handle. The flush
/// then follows the directory that owns the new entry, not a pathname that a
/// swap can retarget. A directory that cannot be reopened for a flush (for
/// example, write and search access without read access) is an error the
/// caller reports as `Published` after the entry lands: publication still
/// proceeds, but the result is never indistinguishable from a completed
/// flush.
fn durability_handle(dir: &Dir) -> Result<Option<File>, ServiceError> {
    #[cfg(test)]
    if FAIL_DURABILITY_HANDLE.with(|flag| flag.replace(false)) {
        return Err(ServiceError::Published(
            "injected durability handle failure".to_owned(),
        ));
    }
    #[cfg(unix)]
    {
        // Reopen through the retained handle: cap-std directory handles use
        // `O_PATH` on Linux, and `fsync` on that descriptor returns `EBADF`.
        // A reopen failure is reported after publication as `Published` by
        // the caller, never silently treated as a completed flush.
        dir.open(Path::new("."))
            .map(|file| Some(file.into_std()))
            .map_err(|error| {
                ServiceError::Published(format!("could not reopen its directory: {error}"))
            })
    }
    #[cfg(not(unix))]
    {
        let _ = dir;
        Ok(None)
    }
}

fn map_zip_error(error: zip::result::ZipError) -> ServiceError {
    match error {
        zip::result::ZipError::Io(error) => ServiceError::Io(error),
        error => ServiceError::Internal(format!("ZIP archive write failed: {error}")),
    }
}

/// Regression test: targeting the write root itself must be refused rather than creating a file inside it.
#[cfg(test)]
#[test]
fn authorized_root_directory_is_not_a_writable_destination() {
    use crate::file_io::RootFileIo;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let base = std::env::temp_dir().join(format!(
        "photrez-root-target-{}-{stamp}",
        std::process::id()
    ));
    std::fs::create_dir_all(&base).expect("root directory is created");
    let base = std::fs::canonicalize(&base).expect("root canonicalizes");
    let target = RootFileIo::new(&[], std::slice::from_ref(&base))
        .expect("root authorizer opens")
        .authorize_output_target(&base)
        .expect("the root path itself is authorized");

    let result = write_file_atomic(&target, b"payload", false);
    assert!(result.is_err(), "the root directory is refused as a file");
    assert!(
        !base
            .join(base.file_name().expect("root has a name"))
            .exists(),
        "no file named after the root was created inside it"
    );
    let _ = std::fs::remove_dir_all(&base);
}

#[cfg(test)]
#[test]
fn case_sensitivity_probe_is_cached_per_directory() {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let base =
        std::env::temp_dir().join(format!("photrez-case-cache-{}-{stamp}", std::process::id()));
    std::fs::create_dir_all(&base).expect("directory is created");
    let base = std::fs::canonicalize(&base).expect("directory canonicalizes");
    let dir = Dir::open_ambient_dir(&base, cap_std::ambient_authority()).expect("dir opens");

    let first = Reservation::new(&dir, Path::new("First.ptz"), &base.join("First.ptz"));
    let key = dir_case_key(dir_identity(&dir), &base.join("First.ptz"));
    let cached = DIR_CASE_CACHE
        .get()
        .and_then(|cache| cache.lock().ok())
        .and_then(|guard| guard.get(&key).copied());
    assert_eq!(
        cached,
        Some(first.case_insensitive),
        "first reservation must populate the per-directory case-sensitivity cache"
    );
    // Invert cached value to prove the second reservation skips disk probing.
    let flipped = !first.case_insensitive;
    DIR_CASE_CACHE
        .get()
        .expect("cache initialized")
        .lock()
        .expect("cache lock")
        .insert(key.clone(), flipped);
    let second = Reservation::new(&dir, Path::new("Second.ptz"), &base.join("Second.ptz"));
    DIR_CASE_CACHE
        .get()
        .expect("cache initialized")
        .lock()
        .expect("cache lock")
        .remove(&key);
    let _ = std::fs::remove_dir_all(&base);

    assert_eq!(
        second.case_insensitive, flipped,
        "subsequent saves in the same directory must reuse the cached result without disk probing"
    );
}

#[cfg(test)]
mod tests;
