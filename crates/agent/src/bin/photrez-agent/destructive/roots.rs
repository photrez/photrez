use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use cap_std::ambient_authority;
use cap_std::fs::Dir;
use serde_json::Value;

use super::error::{error, pre_stage_failed};
use super::{QUARANTINE_DIR, TOKEN_DIR};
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
    let dir = Arc::new(opened);
    let mut handles = root_handles()
        .lock()
        .map_err(|_| error("internal", "root handle cache was poisoned".to_owned()))?;
    Ok(handles.entry(root.to_owned()).or_insert(dir).clone())
}

/// Pin canonical write-root handles at startup so destructive MCP calls never lazily open swapped paths.
pub(crate) fn pin_write_roots(write_roots: &[PathBuf]) -> Result<Vec<(PathBuf, Arc<Dir>)>, String> {
    let mut pinned = Vec::with_capacity(write_roots.len());
    for root in write_roots {
        let canonical = fs::canonicalize(root)
            .map_err(|err| format!("cannot canonicalize write root {}: {err}", root.display()))?;
        let dir = trusted_root_dir(&canonical)
            .map_err(|err| format!("cannot pin write root {}: {err}", root.display()))?;
        pinned.push((canonical, dir));
    }
    Ok(pinned)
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

fn component_eq(left: std::path::Component<'_>, right: std::path::Component<'_>) -> bool {
    if cfg!(any(windows, target_os = "macos")) {
        left.as_os_str()
            .to_string_lossy()
            .eq_ignore_ascii_case(&right.as_os_str().to_string_lossy())
    } else {
        left == right
    }
}

fn component_name_matches(name: &std::ffi::OsStr, expected: &str) -> bool {
    if cfg!(any(windows, target_os = "macos")) {
        name.to_string_lossy().eq_ignore_ascii_case(expected)
    } else {
        name == std::ffi::OsStr::new(expected)
    }
}

pub(super) fn is_under_reserved_dir(root: &Path, path: &Path) -> bool {
    let mut path_parts = path.components();
    for root_part in root.components() {
        match path_parts.next() {
            Some(part) if component_eq(part, root_part) => {}
            _ => return false,
        }
    }
    matches!(
        path_parts.next(),
        Some(std::path::Component::Normal(name))
            if component_name_matches(name, QUARANTINE_DIR)
                || component_name_matches(name, TOKEN_DIR)
    )
}

fn is_reserved_relative(relative: &Path) -> bool {
    matches!(
        relative.components().next(),
        Some(std::path::Component::Normal(name))
            if component_name_matches(name, QUARANTINE_DIR)
                || component_name_matches(name, TOKEN_DIR)
    )
}

/// Open a capability restricted to the authorized write root. Every later
/// filesystem call uses a path relative to this handle, so a symlink cannot
/// redirect a write outside the root.
pub(super) fn root_dir_for(
    path: &Path,
    roots: &[PathBuf],
) -> Result<(Arc<Dir>, PathBuf, PathBuf), Value> {
    // Exclude quarantine and token subtrees of every configured root before the deepest root wins.
    for root in roots {
        if let Ok(canonical) = fs::canonicalize(root)
            && is_under_reserved_dir(&canonical, path)
        {
            return Err(error(
                "invalid_input",
                "quarantine and token files cannot be destructive targets".to_owned(),
            ));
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
    if is_reserved_relative(relative) {
        return Err(error(
            "invalid_input",
            "quarantine and token files cannot be destructive targets".to_owned(),
        ));
    }
    let dir = trusted_root_dir(&root)?;
    Ok((dir, root, relative.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::{is_under_reserved_dir, root_dir_for};
    use crate::destructive::execute;
    use crate::destructive::{QUARANTINE_DIR, TOKEN_DIR};
    use serde_json::{Map, Value, json};
    use std::fs;
    use std::path::PathBuf;

    fn temp_root(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "photrez-reserved-dir-{label}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("temp root created");
        fs::canonicalize(&dir).expect("temp root canonicalizes")
    }

    #[test]
    fn token_and_quarantine_dirs_are_rejected_for_destructive_operations() {
        let root = temp_root("ops");
        let roots = vec![root.clone()];
        let source = root.join("source.ptz");
        fs::write(&source, b"payload").expect("source created");

        // Prepare a real token so `.photrez-tokens/token-*.json` exists on disk.
        let mut prepare_fields = Map::new();
        prepare_fields.insert("operation".to_owned(), json!("delete_file"));
        prepare_fields.insert("path".to_owned(), json!(source.to_string_lossy()));
        let prepared = execute("prepare_destructive", &prepare_fields, true, &roots, &roots);
        let token = prepared["result"]["confirmation_token"]
            .as_str()
            .expect("confirmation token issued");
        let token_file = root.join(TOKEN_DIR).join(format!("token-{token}.json"));
        assert!(token_file.is_file(), "token record exists");

        let candidates = [
            token_file.clone(),
            root.join(".PHOTREZ-TOKENS")
                .join(format!("token-{token}.json")),
            root.join(QUARANTINE_DIR).join("entry.bin"),
            root.join(".PHOTREZ-QUARANTINE").join("entry.bin"),
        ];
        for candidate in &candidates {
            if cfg!(any(windows, target_os = "macos"))
                || candidate == &token_file
                || candidate == &root.join(QUARANTINE_DIR).join("entry.bin")
            {
                assert!(
                    is_under_reserved_dir(&root, candidate),
                    "reserved path must be detected: {}",
                    candidate.display()
                );
                assert!(
                    root_dir_for(candidate, &roots).is_err(),
                    "root_dir_for must reject reserved path: {}",
                    candidate.display()
                );
                for op in ["delete_file", "overwrite_file"] {
                    let mut fields = Map::new();
                    fields.insert("operation".to_owned(), Value::from(op));
                    fields.insert("path".to_owned(), json!(candidate.to_string_lossy()));
                    let res = execute("prepare_destructive", &fields, true, &roots, &roots);
                    assert_eq!(res["ok"], json!(false), "{op} on {}", candidate.display());
                    assert_eq!(res["error"]["code"], json!("invalid_input"));
                }
                let mut del = Map::new();
                del.insert("path".to_owned(), json!(candidate.to_string_lossy()));
                del.insert("confirmation_token".to_owned(), json!(token));
                let res = execute("delete_file", &del, true, &roots, &roots);
                assert_eq!(res["ok"], json!(false));

                let mut ov = Map::new();
                ov.insert("source".to_owned(), json!(source.to_string_lossy()));
                ov.insert("path".to_owned(), json!(candidate.to_string_lossy()));
                ov.insert("confirmation_token".to_owned(), json!(token));
                let res = execute("overwrite_file", &ov, true, &roots, &roots);
                assert_eq!(res["ok"], json!(false));
            }
        }
        let _ = fs::remove_dir_all(&root);
    }
}
