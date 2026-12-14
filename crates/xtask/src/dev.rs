//! The interactive dev loop: `cargo xtask dev`.
//!
//! The windows-gnu link chain needs the MinGW directory on `PATH`: the linker
//! and `windres` (the gpui-pre build script) load MinGW runtime DLLs from it.
//! Without it the loader aborts with `STATUS_DLL_NOT_FOUND` (0xC0000135),
//! which collect2 reports as `ld returned 53 exit status`.
//!
//! The directory goes on the CHILD process `PATH` only; the caller's
//! environment is untouched. The MSVC toolchain needs no MinGW directory, so
//! nothing is prepended there.

use std::ffi::OsString;
use std::path::PathBuf;
use std::process::Command;

/// Candidate linker directories, in the order they are tried. The search
/// stays portable instead of trusting one machine's drive letter.
/// `%USERPROFILE%` expands to the real profile directory.
const MINGW_BIN_CANDIDATES: &[&str] = &[
    r"C:\msys64\mingw64\bin",
    r"C:\Program Files\Git\mingw64\bin",
    r"%USERPROFILE%\scoop\apps\msys2\current\mingw64\bin",
];

/// Directory holding `gcc.exe` for the gnu link chain: a known MSYS2
/// installation first, then whatever `gcc.exe` already resolves to on `PATH`.
pub(crate) fn find_mingw_bin() -> Option<PathBuf> {
    for candidate in MINGW_BIN_CANDIDATES {
        let dir = PathBuf::from(expand_user_profile(candidate));
        if dir.join("gcc.exe").is_file() {
            return Some(dir);
        }
    }
    let path = std::env::var_os("PATH")?;
    first_gcc_dir(std::env::split_paths(&path))
}

/// The first directory in `paths` that holds `gcc.exe`.
fn first_gcc_dir(mut paths: impl Iterator<Item = PathBuf>) -> Option<PathBuf> {
    paths.find(|dir| dir.join("gcc.exe").is_file())
}

/// The active toolchain's host triple, for example
/// `x86_64-pc-windows-gnu` or `x86_64-pc-windows-msvc`.
pub(crate) fn toolchain_host() -> Option<String> {
    let output = Command::new("rustc")
        .arg("--print")
        .arg("host-tuple")
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let host = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    (!host.is_empty()).then_some(host)
}

/// True when the active toolchain is the Windows GNU one, which is the only
/// chain that needs the MinGW directory on `PATH`.
fn needs_mingw_on_path() -> bool {
    toolchain_host().is_some_and(|host| host.ends_with("-windows-gnu"))
}

/// Replace a `%USERPROFILE%` prefix with the real profile directory. Paths
/// without the marker pass through unchanged.
fn expand_user_profile(path: &str) -> String {
    match path.strip_prefix(r"%USERPROFILE%") {
        Some(rest) => match std::env::var_os("USERPROFILE") {
            Some(profile) => {
                let mut expanded = profile.into_string().unwrap_or_default();
                expanded.push_str(rest);
                expanded
            }
            None => path.to_owned(),
        },
        None => path.to_owned(),
    }
}

/// Build and run the app with the linker directory on the child `PATH`.
/// Extra arguments are forwarded to the application binary after `--`.
pub fn run(args: &[String]) -> i32 {
    run_inner(args, None)
}

/// UI iteration profile: same linker fix as `dev`, with the app crate at
/// opt-level 0 (`dev-ui` in the workspace `Cargo.toml`).
pub fn run_ui(args: &[String]) -> i32 {
    run_inner(args, Some("dev-ui"))
}

fn run_inner(args: &[String], profile: Option<&str>) -> i32 {
    let mut cmd = Command::new("cargo");
    cmd.arg("run");
    if let Some(profile) = profile {
        cmd.args(["--profile", profile]);
    }
    cmd.args(["-p", "photrez", "--bin", "photrez"]);
    if !args.is_empty() {
        cmd.arg("--").args(args);
    }

    // Only the windows-gnu chain needs the MinGW directory on PATH. A
    // contributor on the MSVC toolchain must not be blocked by a missing
    // MSYS2 install, so the directory is added only when it is required.
    if needs_mingw_on_path() {
        let Some(mingw) = find_mingw_bin() else {
            eprintln!(
                "xtask dev: the active toolchain is windows-gnu, but no MinGW directory \
                 was found. Tried: {}. Install MSYS2, then: pacman -S mingw-w64-x86_64-gcc",
                MINGW_BIN_CANDIDATES.join(", ")
            );
            return 1;
        };
        println!("xtask dev: linker directory {}", mingw.display());
        let child_path = match std::env::var_os("PATH") {
            Some(existing) => {
                let mut prepended = OsString::from(&mingw);
                prepended.push(";");
                prepended.push(existing);
                prepended
            }
            None => OsString::from(&mingw),
        };
        cmd.env("PATH", child_path);
    }

    match cmd.status() {
        Ok(status) => status.code().unwrap_or(1),
        Err(e) => {
            eprintln!("xtask dev: failed to start cargo: {e}");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gcc_dir_skips_entries_without_gcc() {
        let root = std::env::temp_dir().join(format!("photrez-xtask-gcc-{}", std::process::id()));
        let empty = root.join("empty");
        let with_gcc = root.join("with-gcc");
        std::fs::create_dir_all(&empty).expect("create empty dir");
        std::fs::create_dir_all(&with_gcc).expect("create gcc dir");
        std::fs::write(with_gcc.join("gcc.exe"), b"").expect("write gcc");

        let found = first_gcc_dir(vec![empty, with_gcc.clone()].into_iter());
        assert_eq!(found, Some(with_gcc));

        std::fs::remove_dir_all(&root).expect("remove fixture");
    }
}
