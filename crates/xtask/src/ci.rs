//! The workspace gate as one command. Mirrors the Rust steps of CI so a local
//! run and a runner evaluate the same commands, without a CI-specific tool.

use std::process::Command;

use super::run::workspace_root;

fn cargo(args: &[&str], label: &str) -> i32 {
    let program = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_owned());
    let mut cmd = Command::new(program);
    cmd.args(args).current_dir(workspace_root());
    // Agent and one-off runs must not leave incremental artifacts in the
    // shared target. An explicit setting from the caller still wins.
    if std::env::var_os("CARGO_INCREMENTAL").is_none() {
        cmd.env("CARGO_INCREMENTAL", "0");
    }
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

fn nextest_available() -> bool {
    Command::new("cargo-nextest")
        .arg("--version")
        .output()
        .is_ok_and(|output| output.status.success())
}

/// `cargo xtask ci`: format, lint, build-independent tests, workspace tests.
pub(crate) fn run_ci() -> i32 {
    let mut steps: Vec<(&str, Vec<&str>)> = vec![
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
                "-p",
                "photrez-bench",
                "--all-targets",
                "--features",
                "input-measurement",
                "--",
                "-D",
                "warnings",
            ],
        ),
        (
            "clippy (no default features)",
            vec![
                "clippy",
                "-p",
                "photrez",
                "--no-default-features",
                "--all-targets",
                "--",
                "-D",
                "warnings",
            ],
        ),
        ("storage tests", vec!["test", "-p", "photrez-storage"]),
        ("agent tests", vec!["test", "-p", "photrez-agent"]),
    ];
    // nextest isolates each test in its own process but does not run
    // doctests; without it, the plain workspace run covers both.
    if nextest_available() {
        steps.push((
            "workspace tests (nextest)",
            vec!["nextest", "run", "--workspace"],
        ));
        steps.push(("doc tests", vec!["test", "--doc", "--workspace"]));
    } else {
        steps.push(("workspace tests", vec!["test", "--workspace"]));
    }
    for (label, args) in steps {
        eprintln!("xtask ci: {label}");
        let code = cargo(&args, label);
        if code != 0 {
            return code;
        }
    }
    0
}
