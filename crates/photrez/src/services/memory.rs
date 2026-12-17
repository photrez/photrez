//! Physical RAM query and the app-wide memory limit.
//!
//! The query is zero-dependency: the platform API on Windows, `/proc/meminfo`
//! on Linux, `sysctlbyname` on macOS, and a 4 GiB fallback. `Auto` keeps half of
//! physical RAM, clamped so a tiny machine still has a working floor and a
//! large one cannot reserve everything.

/// Settings key for the memory cap. `auto` or a size in MiB.
pub const LIMIT_KEY: &str = "photrez.memory_limit_mb";
/// Settings key for the pixel-history depth.
pub const HISTORY_KEY: &str = "photrez.history_states";

pub const MIB: u64 = 1024 * 1024;
pub const GIB: u64 = 1024 * MIB;

/// The `Auto` cap never drops below this, even on a small machine.
pub const MIN_LIMIT_BYTES: u64 = 512 * MIB;
/// The `Auto` cap never rises above this, even on a large one.
pub const MAX_LIMIT_BYTES: u64 = 16 * GIB;
/// Used when the platform query is unavailable.
pub const FALLBACK_RAM_BYTES: u64 = 4 * GIB;

pub const DEFAULT_HISTORY_STATES: usize = 50;

/// Total physical RAM in bytes, or [`FALLBACK_RAM_BYTES`] when the platform
/// query fails.
pub fn physical_ram_bytes() -> u64 {
    platform_ram_bytes().unwrap_or(FALLBACK_RAM_BYTES)
}

/// The `Auto` limit for a given RAM size: half of it, clamped.
pub fn auto_limit_bytes(ram_bytes: u64) -> u64 {
    (ram_bytes / 2).clamp(MIN_LIMIT_BYTES, MAX_LIMIT_BYTES)
}

/// Resolve the stored limit: `auto`, a MiB count, or the default (`auto`).
pub fn limit_bytes(stored: Option<&str>) -> u64 {
    match stored.and_then(parse_mib) {
        Some(mib) => mib.saturating_mul(MIB),
        None => auto_limit_bytes(physical_ram_bytes()),
    }
}

/// The stored MiB count, `None` for `auto` or junk.
pub fn parse_mib(stored: &str) -> Option<u64> {
    let text = stored.trim();
    if text.eq_ignore_ascii_case("auto") || text.is_empty() {
        return None;
    }
    text.parse::<u64>().ok().filter(|mib| *mib > 0)
}

/// Resolve the stored history depth, clamped to the supported range.
pub fn history_states(stored: Option<&str>) -> usize {
    stored
        .and_then(|value| value.trim().parse::<usize>().ok())
        .unwrap_or(DEFAULT_HISTORY_STATES)
        .clamp(25, 200)
}

/// A short human form: whole MiB below one GiB, one decimal above.
pub fn format_bytes(bytes: u64) -> String {
    if bytes >= GIB {
        format!("{:.1} GiB", bytes as f64 / GIB as f64)
    } else {
        format!("{} MiB", bytes / MIB)
    }
}

#[cfg(windows)]
#[allow(unsafe_code)] // SAFETY: one GlobalMemoryStatusEx call on a zeroed struct of the size it is told.
fn platform_ram_bytes() -> Option<u64> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};

    // SAFETY: MEMORYSTATUSEX is plain integer fields, so all-zero is valid.
    let mut status: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    status.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
    // SAFETY: `status` is live and correctly sized, and `dwLength` names that
    // size; the call writes only inside it.
    let ok = unsafe { GlobalMemoryStatusEx(&mut status) };
    (ok != 0).then_some(status.ullTotalPhys)
}

#[cfg(target_os = "linux")]
fn platform_ram_bytes() -> Option<u64> {
    let text = std::fs::read_to_string("/proc/meminfo").ok()?;
    let line = text.lines().find(|line| line.starts_with("MemTotal:"))?;
    let kib = line.split_whitespace().nth(1)?.parse::<u64>().ok()?;
    Some(kib * 1024)
}

#[cfg(target_os = "macos")]
#[allow(unsafe_code)] // SAFETY: one sysctlbyname call writing into a live u64.
fn platform_ram_bytes() -> Option<u64> {
    use std::ffi::{CString, c_void};

    unsafe extern "C" {
        fn sysctlbyname(
            name: *const std::ffi::c_char,
            oldp: *mut c_void,
            oldlenp: *mut usize,
            newp: *mut c_void,
            newlen: usize,
        ) -> std::ffi::c_int;
    }

    let name = CString::new("hw.memsize").ok()?;
    let mut bytes: u64 = 0;
    let mut size = std::mem::size_of::<u64>();
    // SAFETY: `name` is a NUL-terminated C string, `bytes`/`size` are a live
    // u64 and its length, and the call writes at most `size` bytes there.
    let ok = unsafe {
        sysctlbyname(
            name.as_ptr(),
            (&mut bytes as *mut u64).cast::<c_void>(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    (ok == 0 && bytes > 0).then_some(bytes)
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
fn platform_ram_bytes() -> Option<u64> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_takes_half_the_ram_and_clamps_both_ends() {
        assert_eq!(auto_limit_bytes(16 * GIB), 8 * GIB);
        assert_eq!(auto_limit_bytes(GIB), MIN_LIMIT_BYTES);
        assert_eq!(auto_limit_bytes(128 * GIB), MAX_LIMIT_BYTES);
    }

    #[test]
    fn the_stored_limit_wins_and_auto_is_the_default() {
        assert_eq!(limit_bytes(Some("2048")), 2 * GIB);
        assert_eq!(
            limit_bytes(Some("auto")),
            auto_limit_bytes(physical_ram_bytes())
        );
        assert_eq!(limit_bytes(None), auto_limit_bytes(physical_ram_bytes()));
        assert_eq!(
            limit_bytes(Some("junk")),
            auto_limit_bytes(physical_ram_bytes())
        );
        assert_eq!(
            limit_bytes(Some("0")),
            auto_limit_bytes(physical_ram_bytes())
        );
    }

    #[test]
    fn history_depth_defaults_and_clamps() {
        assert_eq!(history_states(None), DEFAULT_HISTORY_STATES);
        assert_eq!(history_states(Some("100")), 100);
        assert_eq!(history_states(Some("1")), 25);
        assert_eq!(history_states(Some("9999")), 200);
        assert_eq!(history_states(Some("junk")), DEFAULT_HISTORY_STATES);
    }

    #[test]
    fn bytes_format_as_mib_or_gib() {
        assert_eq!(format_bytes(512 * MIB), "512 MiB");
        assert_eq!(format_bytes(2 * GIB), "2.0 GiB");
        assert_eq!(format_bytes(1536 * MIB), "1.5 GiB");
    }

    #[test]
    fn the_platform_query_reports_ram_or_the_documented_fallback() {
        let ram = physical_ram_bytes();
        assert!(
            ram >= FALLBACK_RAM_BYTES.min(1),
            "a machine reports some positive RAM or the fallback"
        );
    }
}
