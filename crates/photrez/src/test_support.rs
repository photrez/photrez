//! Shared scratch filesystem helpers for unit tests.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_SCRATCH_DIRECTORY: AtomicU64 = AtomicU64::new(0);

/// A unique scratch directory under the system temp root, removed on drop.
pub(crate) struct ScratchDirectory(PathBuf);

impl ScratchDirectory {
    pub(crate) fn new() -> Self {
        for _ in 0..32 {
            let id = NEXT_SCRATCH_DIRECTORY.fetch_add(1, Ordering::Relaxed);
            let path =
                std::env::temp_dir().join(format!("photrez-test-{}-{id}", std::process::id()));
            match std::fs::create_dir(&path) {
                // Resolve the scratch root: a temp directory can sit behind a
                // symbolic link, which the file boundary rejects anywhere in a
                // path.
                Ok(()) => return Self(std::fs::canonicalize(&path).unwrap_or(path)),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => panic!("create test directory: {error}"),
            }
        }
        panic!("could not allocate a unique test directory");
    }

    pub(crate) fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for ScratchDirectory {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
