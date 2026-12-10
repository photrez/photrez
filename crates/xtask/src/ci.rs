//! The workspace gate as one command. Mirrors the Rust steps of CI so a local
//! run and a runner evaluate the same commands, without a CI-specific tool.

use std::process::Command;

use super::run::workspace_root;

fn cargo(args: &[&str], label: &str) -> i32 {
    let program = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_owned());
    let mut cmd = Command::new(program);
    cmd.args(args).current_dir(workspace_root());
    match cmd.status() {
        Ok(exit) if exit.success() => 0,
        Ok(exit) => {
            eprintln!("xtask ci: {label} exited with {}", exit.code().unwrap_or(1));
            exit.code().unwrap_or(1)
        }
        Err(error) => {
            eprintln!("xtask ci: {label} failed to start: {error}");
            1
        }
    }
}

/// `cargo xtask ci`: format, lint, build-independent tests, workspace tests.
pub(crate) fn run_ci() -> i32 {
    for (label, args) in [
        ("format", vec!["fmt", "--check"]),
        (
            "clippy",
            vec![
                "clippy",
                "--workspace",
                "--all-targets",
                "--",
                "-D",
                "warnings",
            ],
        ),
        (
            "clippy (measurement feature)",
            vec![
                "clippy",
                "-p",
                "photrez",
                "--all-targets",
                "--features",
                "input-measurement",
                "--",
                "-D",
                "warnings",
            ],
        ),
        ("core tests", vec!["test", "-p", "photrez-core"]),
        ("storage tests", vec!["test", "-p", "photrez-storage"]),
        ("agent tests", vec!["test", "-p", "photrez-agent"]),
        ("workspace tests", vec!["test", "--workspace"]),
    ] {
        eprintln!("xtask ci: {label}");
        let refs: Vec<&str> = args.to_vec();
        let code = cargo(&refs, label);
        if code != 0 {
            return code;
        }
    }
    0
}
