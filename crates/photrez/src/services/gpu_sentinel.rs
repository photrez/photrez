//! Version-stamped crash sentinel for GPU viewport startup probing.
//!
//! Writes `gpu-probe.lock` before the first GPU init/present in a session and
//! removes it as soon as the first GPU frame presents cleanly (or on clean
//! fallback/exit). If the process crashes mid-probe, the next launch sees the
//! matching `<version>:<backend>` stamp and starts in CPU mode automatically.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use photrez_gpu::ViewportMode;

const SENTINEL_FILE_NAME: &str = "gpu-probe.lock";
#[cfg_attr(
    not(any(windows, target_os = "linux", target_os = "macos", test)),
    allow(dead_code)
)]
static NEXT_TEMP_ID: AtomicU64 = AtomicU64::new(0);

/// Stable backend identifier embedded in the crash sentinel stamp.
pub(crate) const fn backend_tag() -> &'static str {
    if cfg!(windows) {
        "windows-d3d11"
    } else if cfg!(target_os = "linux") {
        "linux-wgpu"
    } else if cfg!(target_os = "macos") {
        "macos-metal"
    } else {
        "unsupported"
    }
}

/// Version + backend stamp written to `gpu-probe.lock`.
pub(crate) fn current_stamp() -> String {
    format!("{}:{}", env!("CARGO_PKG_VERSION"), backend_tag())
}

/// Manages `gpu-probe.lock` inside `user_cache_root()`.
#[derive(Clone, Debug)]
pub(crate) struct GpuSentinel {
    root: Option<PathBuf>,
    stamp: String,
    armed: bool,
    verified_this_session: bool,
}

impl GpuSentinel {
    /// Production sentinel rooted in `user_cache_root()`.
    pub(crate) fn new(root: Option<PathBuf>) -> Self {
        Self {
            root,
            stamp: current_stamp(),
            armed: false,
            verified_this_session: false,
        }
    }

    /// No-op sentinel used when no cache directory is available or under unit tests.
    pub(crate) fn disabled() -> Self {
        Self::new(None)
    }

    #[cfg(test)]
    pub(crate) fn with_stamp(root: PathBuf, stamp: impl Into<String>) -> Self {
        Self {
            root: Some(root),
            stamp: stamp.into(),
            armed: false,
            verified_this_session: false,
        }
    }

    pub(crate) fn lock_path(&self) -> Option<PathBuf> {
        self.root.as_ref().map(|root| root.join(SENTINEL_FILE_NAME))
    }

    /// Returns true when a same-version lock exists; clears stale locks from older versions.
    pub(crate) fn startup_tripped(&self) -> bool {
        let Some(path) = self.lock_path() else {
            return false;
        };
        let Ok(contents) = std::fs::read_to_string(&path) else {
            return false;
        };
        if contents.trim() == self.stamp {
            return true;
        }
        let _ = std::fs::remove_file(&path);
        false
    }

    /// Atomically write `gpu-probe.lock` before the first GPU init/present attempt.
    #[cfg_attr(
        not(any(windows, target_os = "linux", target_os = "macos", test)),
        allow(dead_code)
    )]
    pub(crate) fn arm_probe(&mut self) {
        if self.verified_this_session || self.armed {
            return;
        }
        let Some(path) = self.lock_path() else {
            return;
        };
        if write_atomic_synced(&path, &self.stamp).is_ok() {
            self.armed = true;
        }
    }

    /// Clear `gpu-probe.lock` after the first GPU frame presents cleanly.
    #[cfg_attr(
        not(any(windows, target_os = "linux", target_os = "macos", test)),
        allow(dead_code)
    )]
    pub(crate) fn mark_present_ok(&mut self) {
        if !self.armed || self.remove_lock() {
            self.armed = false;
            self.verified_this_session = true;
        }
    }

    /// Remove `gpu-probe.lock` on graceful refusal, mode switch to CPU, or clean shutdown.
    pub(crate) fn disarm(&mut self) {
        if self.armed && self.remove_lock() {
            self.armed = false;
        }
    }

    /// Clear any previous tripped sentinel when the user explicitly selects Auto (GPU).
    pub(crate) fn reset_for_manual_retry(&mut self) {
        if self.remove_lock() {
            self.armed = false;
            self.verified_this_session = false;
        }
    }

    fn remove_lock(&self) -> bool {
        let Some(path) = self.lock_path() else {
            return true;
        };
        match std::fs::remove_file(path) {
            Ok(()) => true,
            Err(error) => error.kind() == std::io::ErrorKind::NotFound,
        }
    }
}

/// Resolve startup viewport mode with crash-sentinel demotion (bypassed by `PHOTREZ_GPU_VIEWPORT=1`).
pub(crate) fn resolve_startup_gpu_mode(
    env: Option<&str>,
    stored: Option<&str>,
    platform_gpu_default: bool,
    sentinel: &GpuSentinel,
) -> ViewportMode {
    let resolved = ViewportMode::resolve(env, stored, platform_gpu_default);
    let forced_by_env = env == Some("1");
    if resolved.enabled() && !forced_by_env && sentinel.startup_tripped() {
        return ViewportMode::Cpu;
    }
    resolved
}

#[cfg_attr(
    not(any(windows, target_os = "linux", target_os = "macos", test)),
    allow(dead_code)
)]
fn write_atomic_synced(path: &Path, payload: &str) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let seq = NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed);
    let temp_name = format!("{SENTINEL_FILE_NAME}.tmp.{}.{seq}", std::process::id());
    let temp_path = path.with_file_name(temp_name);
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp_path)?;
    if let Err(error) = file
        .write_all(payload.as_bytes())
        .and_then(|_| file.sync_all())
    {
        drop(file);
        let _ = std::fs::remove_file(&temp_path);
        return Err(error);
    }
    drop(file);
    if let Err(error) = std::fs::rename(&temp_path, path) {
        let _ = std::fs::remove_file(&temp_path);
        return Err(error);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "photrez-gpu-sentinel-{}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    #[test]
    fn fresh_start_arms_and_clears_on_first_clean_present() {
        let dir = scratch_dir("fresh");
        let mut sentinel = GpuSentinel::with_stamp(dir.clone(), "0.2.0:linux-wgpu");
        let lock = sentinel.lock_path().expect("lock path");

        assert!(!sentinel.startup_tripped());
        assert_eq!(
            resolve_startup_gpu_mode(None, None, true, &sentinel),
            ViewportMode::Auto
        );

        sentinel.arm_probe();
        assert!(lock.exists(), "arm_probe must write gpu-probe.lock");
        assert_eq!(
            std::fs::read_to_string(&lock).expect("read lock"),
            "0.2.0:linux-wgpu"
        );

        sentinel.mark_present_ok();
        assert!(!lock.exists(), "mark_present_ok must remove gpu-probe.lock");

        // Subsequent frames in the same verified session never rewrite the lock file.
        sentinel.arm_probe();
        assert!(!lock.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn leftover_same_version_sentinel_demotes_startup_to_cpu() {
        let dir = scratch_dir("tripped");
        let mut prior = GpuSentinel::with_stamp(dir.clone(), "0.2.0:linux-wgpu");
        prior.arm_probe();
        // Simulate crash: `prior` is abandoned without mark_present_ok or disarm.

        let next = GpuSentinel::with_stamp(dir.clone(), "0.2.0:linux-wgpu");
        assert!(next.startup_tripped());
        assert_eq!(
            resolve_startup_gpu_mode(None, None, true, &next),
            ViewportMode::Cpu
        );
        assert_eq!(
            resolve_startup_gpu_mode(None, Some("auto"), true, &next),
            ViewportMode::Cpu
        );
        // Explicit environment override still allows forcing a probe.
        assert_eq!(
            resolve_startup_gpu_mode(Some("1"), None, true, &next),
            ViewportMode::Auto
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn upgraded_version_sentinel_clears_and_retries_auto() {
        let dir = scratch_dir("upgraded");
        let mut old_version = GpuSentinel::with_stamp(dir.clone(), "0.2.0:linux-wgpu");
        old_version.arm_probe();
        let lock = old_version.lock_path().expect("lock path");
        assert!(lock.exists());

        let upgraded = GpuSentinel::with_stamp(dir.clone(), "0.2.1:linux-wgpu");
        assert!(!upgraded.startup_tripped());
        assert!(!lock.exists(), "stale lock from older version is removed");
        assert_eq!(
            resolve_startup_gpu_mode(None, None, true, &upgraded),
            ViewportMode::Auto
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn manual_retry_clears_tripped_sentinel_and_rearms() {
        let dir = scratch_dir("manual-retry");
        let mut prior = GpuSentinel::with_stamp(dir.clone(), "0.2.0:linux-wgpu");
        prior.arm_probe();

        let mut next = GpuSentinel::with_stamp(dir.clone(), "0.2.0:linux-wgpu");
        assert!(next.startup_tripped());
        next.reset_for_manual_retry();
        assert!(!next.startup_tripped());
        next.arm_probe();
        assert!(next.lock_path().expect("lock path").exists());
        next.disarm();
        assert!(!next.lock_path().expect("lock path").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn macos_metal_stamp_demotes_crash_and_resets_across_backends() {
        let dir = scratch_dir("macos-metal");
        let mut prior = GpuSentinel::with_stamp(dir.clone(), "0.2.0:macos-metal");
        prior.arm_probe();

        let next = GpuSentinel::with_stamp(dir.clone(), "0.2.0:macos-metal");
        assert!(next.startup_tripped());
        assert_eq!(
            resolve_startup_gpu_mode(None, None, true, &next),
            ViewportMode::Cpu
        );

        let other_backend = GpuSentinel::with_stamp(dir.clone(), "0.2.0:linux-wgpu");
        assert!(!other_backend.startup_tripped());
        assert!(!next.lock_path().expect("lock path").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
