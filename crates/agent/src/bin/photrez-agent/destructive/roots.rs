use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use cap_std::ambient_authority;
use cap_std::fs::Dir;
use serde_json::Value;

use super::QUARANTINE_DIR;
use super::error::{error, pre_stage_failed};
pub(super) static ROOT_HANDLES: OnceLock<Mutex<HashMap<PathBuf, Arc<Dir>>>> = OnceLock::new();

pub(super) fn root_handles() -> &'static Mutex<HashMap<PathBuf, Arc<Dir>>> {
    ROOT_HANDLES.get_or_init(|| Mutex::new(HashMap::new()))
}
/// Reuse one handle per canonical root. Reopening a configured path lets a
/// symlink swapped in later redirect a write or a recovery outside that root.
pub(super) fn trusted_root_dir(root: &Path) -> Result<Arc<Dir>, Value> {
    if let Some(handle) = root_handles()
        .lock()
        .ok()
        .and_then(|handles| handles.get(root).cloned())
    {
        return Ok(handle);
    }
    let opened = Dir::open_ambient_dir(root, ambient_authority())
        .map_err(|cause| pre_stage_failed(format!("cannot open write root: {cause}")))?;
    let handle = Arc::new(opened);
    let mut handles = root_handles()
        .lock()
        .map_err(|_| error("internal", "root handle cache was poisoned".to_owned()))?;
    Ok(handles.entry(root.to_owned()).or_insert(handle).clone())
}
pub(super) fn inside(path: &Path, roots: &[PathBuf]) -> bool {
    roots.iter().any(|root| path.starts_with(root))
}

/// Sidecars and token ledgers store paths as JSON strings. `to_str` is the
/// lossless form: when it returns `Some`, `PathBuf::from` rebuilds the same
/// native path. Reject other paths before recording or authorizing them.
pub(super) fn lossless_path_text(path: &Path) -> Option<&str> {
    path.to_str()
}

pub(super) fn canonical_in(path: &str, roots: &[PathBuf]) -> Result<PathBuf, Value> {
    let raw = PathBuf::from(path);
    let resolved = match fs::canonicalize(&raw) {
        Ok(path) => path,
        Err(_) => {
            let absolute = if raw.is_absolute() {
                raw.clone()
            } else {
                std::env::current_dir()
                    .map(|dir| dir.join(&raw))
                    .map_err(|e| error("invalid_input", format!("cannot resolve path: {e}")))?
            };
            let parent = absolute
                .parent()
                .ok_or_else(|| error("invalid_input", format!("path has no parent: {path}")))?;
            let canonical_parent = fs::canonicalize(parent).map_err(|_| {
                error(
                    "invalid_input",
                    format!("path does not exist or cannot be resolved: {path}"),
                )
            })?;
            canonical_parent.join(
                absolute
                    .file_name()
                    .ok_or_else(|| error("invalid_input", format!("path has no name: {path}")))?,
            )
        }
    };
    let canonical_roots: Vec<PathBuf> = roots
        .iter()
        .filter_map(|root| fs::canonicalize(root).ok())
        .collect();
    if !inside(&resolved, &canonical_roots) {
        return Err(error(
            "path_outside_root",
            format!("path is outside the configured roots: {path}"),
        ));
    }
    Ok(resolved)
}

/// Select the write root that contains `path`. Pick the deepest canonical match
/// when roots are nested, so staging stays on the target filesystem. Raw
/// argument depth is not enough: two arguments with different spellings can
/// resolve to nested paths in the other order.
pub(super) fn select_write_root<'a>(
    path: &Path,
    roots: &'a [PathBuf],
) -> Result<&'a PathBuf, Value> {
    roots
        .iter()
        .filter_map(|root| {
            let canonical = fs::canonicalize(root).ok()?;
            path.starts_with(&canonical)
                .then_some((canonical.components().count(), root))
        })
        .max_by_key(|(depth, _)| *depth)
        .map(|(_, root)| root)
        .ok_or_else(|| {
            error(
                "path_outside_root",
                "no write root contains the path".to_owned(),
            )
        })
}

/// Canonical root used to open the capability directory. The canonical form
/// also matches the paths returned by `canonical_in`.
pub(super) fn write_root_for(path: &Path, roots: &[PathBuf]) -> Result<PathBuf, Value> {
    fs::canonicalize(select_write_root(path, roots)?).map_err(|_| {
        error(
            "path_outside_root",
            "no write root contains the path".to_owned(),
        )
    })
}

#[cfg(test)]
pub(super) fn quarantine_root_for(path: &Path, roots: &[PathBuf]) -> Result<PathBuf, Value> {
    Ok(select_write_root(path, roots)?.join(QUARANTINE_DIR))
}

/// Open a capability restricted to the authorized write root. Every later
/// filesystem call uses a path relative to this handle, so a symlink cannot
/// redirect a write outside the root.
pub(super) fn root_dir_for(
    path: &Path,
    roots: &[PathBuf],
) -> Result<(Arc<Dir>, PathBuf, PathBuf), Value> {
    // Exclude quarantine subtrees of every configured root before the
    // deepest root wins: a root configured inside another root's
    // quarantine would otherwise reframe a recovery file as ordinary.
    for root in roots {
        if let Ok(canonical) = fs::canonicalize(root) {
            let quarantine = canonical.join(QUARANTINE_DIR);
            if path.starts_with(&quarantine) {
                return Err(error(
                    "invalid_input",
                    "quarantine files cannot be destructive targets".to_owned(),
                ));
            }
        }
    }
    let root = write_root_for(path, roots)?;
    let relative = path.strip_prefix(&root).map_err(|_| {
        error(
            "path_outside_root",
            "path is outside the configured roots".to_owned(),
        )
    })?;
    if relative.as_os_str().is_empty() {
        return Err(error(
            "invalid_input",
            "path is a root directory".to_owned(),
        ));
    }
    if relative.starts_with(Path::new(QUARANTINE_DIR)) {
        return Err(error(
            "invalid_input",
            "quarantine files cannot be destructive targets".to_owned(),
        ));
    }
    let dir = trusted_root_dir(&root)?;
    Ok((dir, root, relative.to_owned()))
}
