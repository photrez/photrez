mod cli;
mod destructive;
mod fields;
mod live;
mod mcp;
mod output;
mod resources;
mod schema;
mod spec;
#[cfg(test)]
mod tests;
#[cfg(unix)]
mod unix_policy;

use std::process::ExitCode;

use clap::error::ErrorKind;
use photrez_agent::agent::Agent;

use crate::cli::parse_args;
use crate::live::run_live;
use crate::mcp::run_mcp;
use crate::output::{collect_args, emit, fail, is_mcp_invocation};

fn main() -> ExitCode {
    let raw: Vec<_> = std::env::args_os().collect();
    let mcp = raw
        .get(1)
        .is_some_and(|value| value.to_str() == Some("mcp"));
    let args = match collect_args(raw) {
        Ok(args) => args,
        Err(message) => {
            // MCP stdout carries only protocol messages, like other arg errors.
            if mcp {
                eprintln!("{message}");
                return ExitCode::FAILURE;
            }
            return fail("operation", &message);
        }
    };
    let parsed = match parse_args(&args) {
        Ok(parsed) => parsed,
        Err(error) => {
            if matches!(
                error.kind(),
                ErrorKind::DisplayHelp | ErrorKind::DisplayVersion
            ) {
                print!("{error}");
                return ExitCode::SUCCESS;
            }
            if is_mcp_invocation(&args) {
                // MCP stdout carries only protocol messages. Report argument
                // errors on stderr before the transport starts.
                eprintln!("{error}");
                return ExitCode::FAILURE;
            }
            return fail("operation", &error.to_string());
        }
    };
    let agent = match Agent::new(&parsed.read_roots, &parsed.write_roots) {
        Ok(agent) => agent,
        Err(error)
            if parsed.tool.is_none() && parsed.live.is_none() && parsed.destructive.is_none() =>
        {
            // MCP stdout carries only protocol messages.
            eprintln!("invalid roots: {error}");
            return ExitCode::FAILURE;
        }
        Err(error) => return fail("operation", &format!("invalid roots: {error}")),
    };
    if let Some(live) = parsed.live.as_ref() {
        return run_live(live);
    }
    if let Some((tool, fields, allowed)) = parsed.destructive.as_ref() {
        let result = destructive::execute(
            tool,
            fields,
            *allowed,
            &parsed.read_roots,
            &parsed.write_roots,
        );
        return emit(&result, parsed.json);
    }
    if parsed.tool.is_none() {
        return match run_mcp(
            agent,
            parsed.read_roots,
            parsed.write_roots,
            parsed.allow_destructive,
        ) {
            Ok(()) => ExitCode::SUCCESS,
            Err(message) => {
                eprintln!("{message}");
                ExitCode::FAILURE
            }
        };
    }
    match (parsed.tool, parsed.op) {
        (Some(tool), Some(op)) => match agent.run(op) {
            Ok(result) => emit(&result, parsed.json),
            Err(error) => emit(&error.to_result(tool), parsed.json),
        },
        _ => fail("operation", "operation was not parsed"),
    }
}
