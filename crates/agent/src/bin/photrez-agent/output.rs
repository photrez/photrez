use std::process::ExitCode;

use photrez_agent::agent::OperationError;
use serde_json::Value;
pub(super) struct DestructiveEffect<'a> {
    pub(super) name: &'a str,
    pub(super) recovery_id: Option<&'a str>,
}

pub(super) fn destructive_effect(result: &Value) -> Option<DestructiveEffect<'_>> {
    let object = result.get("result")?.as_object()?;
    let name = ["deleted", "overwritten", "restored"]
        .into_iter()
        .find(|key| object.get(*key).and_then(Value::as_bool) == Some(true))?;
    let recovery_id = object.get("entry_id").and_then(Value::as_str);
    Some(DestructiveEffect { name, recovery_id })
}

pub(super) fn emit(result: &Value, json_mode: bool) -> ExitCode {
    let ok = result.get("ok").and_then(Value::as_bool).unwrap_or(false);
    if json_mode {
        println!(
            "{}",
            serde_json::to_string(result).unwrap_or_else(|_| result.to_string())
        );
    } else if ok {
        let operation = result
            .get("operation")
            .and_then(Value::as_str)
            .unwrap_or("operation");
        let changed = result
            .get("changed")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if operation == "prepare_destructive" {
            let path = result
                .get("result")
                .and_then(|value| value.get("path"))
                .and_then(Value::as_str)
                .unwrap_or("");
            let token = result
                .get("result")
                .and_then(|value| value.get("confirmation_token"))
                .and_then(Value::as_str)
                .unwrap_or("");
            println!("{operation}: ok, changed={changed}, path={path}, confirmation_token={token}");
        } else if let Some(effect) = destructive_effect(result) {
            // A destructive result names its effect and recovery id under
            // `result`; the top-level `changed` field does not exist. Print the
            // real effect so a plain caller can still recover the file.
            match effect.recovery_id {
                Some(entry_id) => println!(
                    "{operation}: ok, effect={}, recovery_id={entry_id}",
                    effect.name
                ),
                None => println!("{operation}: ok, effect={}", effect.name),
            }
        } else {
            match result.get("output_path").and_then(Value::as_str) {
                Some(path) => println!("{operation}: ok, changed={changed}, output={path}"),
                None => println!("{operation}: ok, changed={changed}"),
            }
        }
    } else if let Some(error) = result.get("error") {
        let code = error
            .get("code")
            .and_then(Value::as_str)
            .unwrap_or("internal");
        let message = error
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("operation failed");
        let next = error
            .get("next_action")
            .and_then(Value::as_str)
            .unwrap_or("retry");
        eprintln!("{code}: {message}\nNext: {next}");
    }
    if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

pub(super) fn fail(operation: &str, message: &str) -> ExitCode {
    let error = OperationError {
        code: "invalid_input",
        message: message.to_owned(),
        next_action: "Check the operation, flags, and paths, then retry.",
    };
    emit(&error.to_result(operation), true)
}

/// True when the raw arguments select the MCP subcommand. Used on the parse
/// error path, where no parsed command is available to inspect.
pub(super) fn is_mcp_invocation(args: &[String]) -> bool {
    args.get(1).is_some_and(|value| value == "mcp")
}

/// Collect the process arguments without panicking on a non-Unicode value.
/// Both MCP and CLI paths need plain strings, so reject that input here.
pub(super) fn collect_args(raw: Vec<std::ffi::OsString>) -> Result<Vec<String>, String> {
    raw.into_iter()
        .map(|arg| {
            arg.into_string()
                .map_err(|_| "arguments must be valid Unicode".to_owned())
        })
        .collect()
}
