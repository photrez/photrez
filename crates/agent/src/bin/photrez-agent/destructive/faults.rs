#[cfg(test)]
use std::cell::Cell;
#[cfg(test)]
use std::sync::atomic::AtomicBool;

/// Test-only injection for a recovery-record write failure. The original has
/// not moved yet at that point. Mirrors the `fail_finalize_sync` pattern in
/// the save stream.
#[cfg(test)]
pub(super) static FAIL_STAGE_METADATA: AtomicBool = AtomicBool::new(false);

/// Test-only injection for a write failure after the recovery sidecar has been
/// created. Cleanup must remove only that sidecar, never a colliding record.
#[cfg(test)]
pub(super) static FAIL_RECORD_WRITE: AtomicBool = AtomicBool::new(false);

/// Test-only injection for a token-record removal that fails after the claim
/// is held. Mirrors the `FAIL_STAGE_METADATA` pattern.
#[cfg(test)]
pub(super) static FAIL_CONSUME_FINALIZE: AtomicBool = AtomicBool::new(false);

// Test-only injection for a hard-link failure. Thread-local so a parallel
// publish on another test thread cannot consume the injected failure.
#[cfg(test)]
thread_local! {
    // Initializers are already const; clippy flags the macro declaration.
    #[allow(clippy::missing_const_for_thread_local)]
    pub(super) static FAIL_HARD_LINK: Cell<bool> = const { Cell::new(false) };
    #[allow(clippy::missing_const_for_thread_local)]
    pub(super) static FAIL_HARD_LINK_TRANSIENT: Cell<bool> = const { Cell::new(false) };
    #[allow(clippy::missing_const_for_thread_local)]
    pub(super) static FAIL_HARD_LINK_PERMISSION: Cell<bool> = const { Cell::new(false) };
    #[allow(clippy::missing_const_for_thread_local)]
    pub(super) static HARD_LINK_FALLBACK_USED: Cell<bool> = const { Cell::new(false) };
}

/// Test-only injection for a source copy failure after a partial write.
#[cfg(test)]
pub(super) static FAIL_SOURCE_COPY: AtomicBool = AtomicBool::new(false);

/// Test-only injection for a stop between sidecar creation and the original
/// moving into quarantine. No staged file may exist at that point.
#[cfg(test)]
pub(super) static FAIL_STAGE_BEFORE_MOVE: AtomicBool = AtomicBool::new(false);

/// Test-only injection that substitutes a directory for the source file after
/// `stage_original`'s regular-file check, before the move. The move-time
/// re-check must refuse it and leave the directory in place.
#[cfg(test)]
pub(super) static SUBSTITUTE_SOURCE_WITH_DIRECTORY: AtomicBool = AtomicBool::new(false);

/// Test-only injection for a directory sync failure after the original has
/// moved into quarantine. The response must still name the recovery id.
#[cfg(test)]
pub(super) static FAIL_STAGE_SYNC: AtomicBool = AtomicBool::new(false);

/// Test-only injection for a temp cleanup failure after publication. The
/// destination is already live and must not be reported as a write failure.
#[cfg(test)]
pub(super) static FAIL_PUBLISH_CLEANUP: AtomicBool = AtomicBool::new(false);

/// Test-only injection for a destination-directory sync failure after the new
/// name exists but before the source link is removed.
#[cfg(test)]
pub(super) static FAIL_PUBLISH_SYNC: AtomicBool = AtomicBool::new(false);

/// Test-only injection for an occupied destination appearing after the restore
/// pre-check. The recovery entry and its staged bytes must stay available.
#[cfg(test)]
pub(super) static FAIL_RESTORE_PUBLISH: AtomicBool = AtomicBool::new(false);

/// Test-only injection for a destination-directory flush that fails after the
/// rename fallback moved the bytes. The rename is visible, so the entry must
/// stay recorded and the caller must not be told the restore failed.
#[cfg(test)]
pub(super) static FAIL_RESTORE_SYNC: AtomicBool = AtomicBool::new(false);

/// Test-only injection for the pre-stage restore probe. A denied probe must
/// refuse the destructive operation before the original moves.
#[cfg(test)]
pub(super) static FAIL_RESTORE_PROBE: AtomicBool = AtomicBool::new(false);
