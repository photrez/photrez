use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use clap::error::ErrorKind;
use clap::{Arg, ArgAction, ArgMatches, Command};
use photrez::agent::{Agent, OperationError};
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, ListToolsResult,
    ServerCapabilities, ServerConfig, Tool,
};
use rmcp::service::RequestContext;
use rmcp::transport::stdio;
use rmcp::{ErrorData as McpError, RoleServer, ServerHandler, ServiceExt};
use serde_json::{Value, json};

struct Parsed {
    operation: String,
    read_roots: Vec<PathBuf>,
    write_roots: Vec<PathBuf>,
    json: bool,
    layer: Option<String>,
    visible: Option<bool>,
    positional: Vec<PathBuf>,
}

fn read_root_arg() -> Arg {
    Arg::new("read-root")
        .long("read-root")
        .value_name("DIR")
        .num_args(1)
        .action(ArgAction::Append)
        .help("Directory an input path may resolve inside; repeatable")
}

fn write_root_arg() -> Arg {
    Arg::new("write-root")
        .long("write-root")
        .value_name("DIR")
        .num_args(1)
        .action(ArgAction::Append)
        .help("Directory an output path may resolve inside; repeatable")
}

fn json_arg() -> Arg {
    Arg::new("json")
        .long("json")
        .action(ArgAction::SetTrue)
        .help("Write one JSON result to stdout")
}

fn input_arg() -> Arg {
    Arg::new("input")
        .value_name("INPUT.ptz")
        .required(true)
        .help("Existing .ptz source")
}

fn cli() -> Command {
    Command::new("photrez-agent")
        .version(env!("CARGO_PKG_VERSION"))
        .about("Inspect and edit Photrez documents without starting the editor")
        .subcommand_required(true)
        .arg_required_else_help(true)
        .subcommand(
            Command::new("inspect")
                .about("List a document's layers, dimensions, and visibility")
                .arg(read_root_arg())
                .arg(json_arg())
                .arg(input_arg()),
        )
        .subcommand(
            Command::new("set-layer-visibility")
                .about("Set one layer's visibility and write a new .ptz")
                .arg(read_root_arg())
                .arg(write_root_arg())
                .arg(
                    Arg::new("layer")
                        .long("layer")
                        .value_name("ID")
                        .num_args(1)
                        .required(true)
                        .help("Layer id from inspect"),
                )
                .arg(
                    Arg::new("visible")
                        .long("visible")
                        .value_name("BOOL")
                        .num_args(1)
                        .value_parser(["true", "false"])
                        .required(true)
                        .help("Requested visibility, true or false"),
                )
                .arg(json_arg())
                .arg(input_arg())
                .arg(Arg::new("output").value_name("OUTPUT.ptz").required(true)),
        )
        .subcommand(
            Command::new("render")
                .about("Render a document to a new PNG")
                .arg(read_root_arg())
                .arg(write_root_arg())
                .arg(json_arg())
                .arg(input_arg())
                .arg(Arg::new("output").value_name("OUTPUT.png").required(true)),
        )
        .subcommand(
            Command::new("mcp")
                .about("Serve the same operations as an MCP stdio server")
                .arg(read_root_arg())
                .arg(write_root_arg()),
        )
}

fn paths(operation: &str, subcommand: &ArgMatches) -> Vec<PathBuf> {
    let mut result = Vec::new();
    if operation != "mcp"
        && let Some(input) = subcommand.get_one::<String>("input")
    {
        result.push(PathBuf::from(input));
    }
    if matches!(operation, "set-layer-visibility" | "render")
        && let Some(output) = subcommand.get_one::<String>("output")
    {
        result.push(PathBuf::from(output));
    }
    result
}

fn parse_args(args: &[String]) -> Result<Parsed, clap::Error> {
    let matches = cli().try_get_matches_from(args.iter().cloned())?;
    let (operation, subcommand) = matches
        .subcommand()
        .ok_or_else(|| clap::Error::raw(ErrorKind::MissingSubcommand, "missing operation"))?;
    let write_roots = if operation == "inspect" {
        Vec::new()
    } else {
        subcommand
            .get_many::<String>("write-root")
            .map(|values| values.map(PathBuf::from).collect())
            .unwrap_or_default()
    };
    let (layer, visible) = if operation == "set-layer-visibility" {
        (
            subcommand.get_one::<String>("layer").cloned(),
            subcommand
                .get_one::<String>("visible")
                .and_then(|value| match value.as_str() {
                    "true" => Some(true),
                    "false" => Some(false),
                    _ => None,
                }),
        )
    } else {
        (None, None)
    };
    Ok(Parsed {
        operation: operation.to_owned(),
        read_roots: subcommand
            .get_many::<String>("read-root")
            .map(|values| values.map(PathBuf::from).collect())
            .unwrap_or_default(),
        write_roots,
        json: matches!(operation, "inspect" | "set-layer-visibility" | "render")
            && subcommand.get_flag("json"),
        layer,
        visible,
        positional: paths(operation, subcommand),
    })
}

fn emit(result: &Value, json_mode: bool) -> ExitCode {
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
        match result.get("output_path").and_then(Value::as_str) {
            Some(path) => println!("{operation}: ok, changed={changed}, output={path}"),
            None => println!("{operation}: ok, changed={changed}"),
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

fn fail(operation: &str, message: &str) -> ExitCode {
    let error = OperationError {
        code: "invalid_input",
        message: message.to_owned(),
        next_action: "Check the operation, flags, and paths, then retry.",
    };
    emit(&error.to_result(operation), true)
}

fn run_cli(parsed: &Parsed, agent: &Agent) -> ExitCode {
    match parsed.operation.as_str() {
        "inspect" => {
            let Some(path) = parsed.positional.first() else {
                return fail("inspect_document", "inspect needs one input .ptz path");
            };
            emit(
                &agent
                    .inspect(path)
                    .unwrap_or_else(|error| error.to_result("inspect_document")),
                parsed.json,
            )
        }
        "set-layer-visibility" => {
            let Some(input) = parsed.positional.first() else {
                return fail(
                    "set_layer_visibility",
                    "set-layer-visibility needs an input .ptz path",
                );
            };
            let Some(output) = parsed.positional.get(1) else {
                return fail(
                    "set_layer_visibility",
                    "set-layer-visibility needs a new output .ptz path",
                );
            };
            let (Some(layer), Some(visible)) = (parsed.layer.as_deref(), parsed.visible) else {
                return fail(
                    "set_layer_visibility",
                    "set-layer-visibility needs --layer <id> and --visible true|false",
                );
            };
            emit(
                &agent
                    .set_layer_visibility(input, layer, visible, output)
                    .unwrap_or_else(|error| error.to_result("set_layer_visibility")),
                parsed.json,
            )
        }
        "render" => {
            let Some(input) = parsed.positional.first() else {
                return fail("render_document", "render needs an input .ptz path");
            };
            let Some(output) = parsed.positional.get(1) else {
                return fail("render_document", "render needs a new output .png path");
            };
            emit(
                &agent
                    .render(input, output)
                    .unwrap_or_else(|error| error.to_result("render_document")),
                parsed.json,
            )
        }
        other => fail(other, &format!("unknown operation {other}")),
    }
}

fn schema_object(value: Value) -> Arc<serde_json::Map<String, Value>> {
    match value {
        Value::Object(map) => Arc::new(map),
        _ => Arc::new(serde_json::Map::new()),
    }
}

fn required(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| (*name).to_owned()).collect()
}

fn argument<'a>(
    args: &'a Option<serde_json::Map<String, Value>>,
    name: &str,
) -> Result<&'a str, McpError> {
    args.as_ref()
        .and_then(|map| map.get(name))
        .and_then(Value::as_str)
        .ok_or_else(|| McpError::invalid_params(format!("missing argument {name}"), None))
}

fn argument_bool(
    args: &Option<serde_json::Map<String, Value>>,
    name: &str,
) -> Result<bool, McpError> {
    args.as_ref()
        .and_then(|map| map.get(name))
        .and_then(Value::as_bool)
        .ok_or_else(|| McpError::invalid_params(format!("missing boolean argument {name}"), None))
}

fn tool_result(operation: &str, result: Result<Value, OperationError>) -> CallToolResult {
    match result {
        Ok(value) => CallToolResult::success(vec![ContentBlock::text(
            serde_json::to_string(&value).unwrap_or_else(|_| value.to_string()),
        )]),
        Err(error) => {
            let value = error.to_result(operation);
            CallToolResult::error(vec![ContentBlock::text(
                serde_json::to_string(&value).unwrap_or_else(|_| value.to_string()),
            )])
        }
    }
}

#[derive(Clone)]
struct AgentServer {
    agent: Arc<Agent>,
}

impl ServerHandler for AgentServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
    }

    async fn list_tools(
        &self,
        _request: Option<rmcp::model::PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, McpError> {
        let inspect_schema = schema_object(json!({
            "type": "object",
            "properties": {
                "path": {"type": "string", "description": "Input .ptz inside a read root"},
            },
            "required": required(&["path"]),
        }));
        let set_schema = schema_object(json!({
            "type": "object",
            "properties": {
                "path": {"type": "string", "description": "Input .ptz inside a read root"},
                "layer_id": {"type": "string", "description": "Layer id to change"},
                "visible": {"type": "boolean", "description": "Requested visibility"},
                "output_path": {"type": "string", "description": "New .ptz inside a write root"},
            },
            "required": required(&["path", "layer_id", "visible", "output_path"]),
        }));
        let render_schema = schema_object(json!({
            "type": "object",
            "properties": {
                "path": {"type": "string", "description": "Input .ptz inside a read root"},
                "output_path": {"type": "string", "description": "New .png inside a write root"},
            },
            "required": required(&["path", "output_path"]),
        }));
        Ok(ListToolsResult {
            tools: vec![
                Tool::new(
                    "inspect_document",
                    "List a document's layers, dimensions, and current visibility",
                    inspect_schema,
                ),
                Tool::new(
                    "set_layer_visibility",
                    "Set one named layer's visibility and write a new .ptz",
                    set_schema,
                ),
                Tool::new(
                    "render_document",
                    "Render a document to a new PNG without changing the source",
                    render_schema,
                ),
            ],
            ..Default::default()
        })
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, McpError> {
        let result = match request.name.as_ref() {
            "inspect_document" => {
                let path = PathBuf::from(argument(&request.arguments, "path")?);
                self.agent.inspect(&path)
            }
            "set_layer_visibility" => {
                let path = PathBuf::from(argument(&request.arguments, "path")?);
                let layer = argument(&request.arguments, "layer_id")?;
                let visible = argument_bool(&request.arguments, "visible")?;
                let output = PathBuf::from(argument(&request.arguments, "output_path")?);
                self.agent
                    .set_layer_visibility(&path, layer, visible, &output)
            }
            "render_document" => {
                let path = PathBuf::from(argument(&request.arguments, "path")?);
                let output = PathBuf::from(argument(&request.arguments, "output_path")?);
                self.agent.render(&path, &output)
            }
            other => {
                return Err(McpError::invalid_params(
                    format!("unknown tool {other}"),
                    None,
                ));
            }
        };
        let operation = match request.name.as_ref() {
            "inspect_document" => "inspect_document",
            "set_layer_visibility" => "set_layer_visibility",
            _ => "render_document",
        };
        Ok(tool_result(operation, result).into())
    }
}

fn run_mcp(agent: Agent) -> Result<(), String> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| format!("cannot start tokio runtime: {error}"))?;
    runtime.block_on(async {
        let server = AgentServer {
            agent: Arc::new(agent),
        }
        .serve(stdio())
        .await
        .map_err(|error| format!("cannot start MCP server: {error}"))?;
        server
            .waiting()
            .await
            .map(|_| ())
            .map_err(|error| format!("MCP server stopped: {error}"))
    })
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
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
            return fail("operation", &error.to_string());
        }
    };
    let agent = match Agent::new(&parsed.read_roots, &parsed.write_roots) {
        Ok(agent) => agent,
        Err(error) => return fail(&parsed.operation, &format!("invalid roots: {error}")),
    };
    if parsed.operation == "mcp" {
        match run_mcp(agent) {
            Ok(()) => ExitCode::SUCCESS,
            Err(message) => {
                eprintln!("{message}");
                ExitCode::FAILURE
            }
        }
    } else {
        run_cli(&parsed, &agent)
    }
}
