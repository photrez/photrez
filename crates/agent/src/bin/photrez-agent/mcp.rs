use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use cap_std::fs::Dir;
use photrez_agent::agent::Agent;
use photrez_storage::file_io::{RootFileIo, root_still_names};
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, ListResourcesResult,
    ListToolsResult, ReadResourceRequestParams, ReadResourceResponse, ReadResourceResult, Resource,
    ResourceContents, ServerCapabilities, ServerConfig, Tool,
};
use rmcp::service::RequestContext;
use rmcp::transport::stdio;
use rmcp::{ErrorData as McpError, RoleServer, ServerHandler, ServiceExt};
use serde_json::{Value, json};

use crate::destructive;
use crate::fields::operation_from_fields;
use crate::live::{LiveFailure, is_live_write, read_handshake_under_root, request_live};
use crate::resources::{
    CAPABILITIES_URI, COMMANDS_URI, DOCUMENTS_URI, ROOTS_URI, capabilities_resource,
    commands_resource, documents_resource, enabled_specs, roots_resource,
};
use crate::schema::{
    LIVE_CALL_ABOUT, LIVE_CALL_TOOL, LIVE_METHODS, annotations_for, live_annotations,
    live_call_schema, schema_for,
};

#[derive(Clone)]
pub(super) struct AgentServer {
    agent: Arc<Agent>,
    read_roots: Arc<Vec<PathBuf>>,
    read_dirs: Arc<Vec<Dir>>,
    write_roots: Arc<Vec<PathBuf>>,
    pinned_write_dirs: Arc<Vec<(PathBuf, Arc<Dir>)>>,
    allow_destructive: bool,
}

impl ServerHandler for AgentServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(
            ServerCapabilities::builder()
                .enable_tools()
                .enable_resources()
                .build(),
        )
    }

    async fn list_resources(
        &self,
        _request: Option<rmcp::model::PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListResourcesResult, McpError> {
        Ok(ListResourcesResult {
            resources: vec![
                Resource::new(DOCUMENTS_URI, "document-inventory"),
                Resource::new(COMMANDS_URI, "command-catalog"),
                Resource::new(CAPABILITIES_URI, "capabilities"),
                Resource::new(ROOTS_URI, "roots"),
            ],
            ..Default::default()
        })
    }

    async fn read_resource(
        &self,
        request: ReadResourceRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<ReadResourceResponse, McpError> {
        let uri = request.uri.clone();
        if !matches!(
            uri.as_str(),
            DOCUMENTS_URI | COMMANDS_URI | CAPABILITIES_URI | ROOTS_URI
        ) {
            return Err(McpError::invalid_params(
                "resource not found",
                Some(json!({"uri": uri})),
            ));
        }
        // Resource reads touch the filesystem. Keep them off the current-thread
        // runtime so a slow directory scan cannot stall unrelated requests.
        let read_roots = self.read_roots.clone();
        let read_dirs = self.read_dirs.clone();
        let write_roots = self.write_roots.clone();
        let allow_destructive = self.allow_destructive;
        let value = tokio::task::spawn_blocking(move || match uri.as_str() {
            DOCUMENTS_URI => documents_resource(&read_roots, &read_dirs),
            COMMANDS_URI => commands_resource(allow_destructive),
            CAPABILITIES_URI => capabilities_resource(&read_roots, &write_roots, allow_destructive),
            ROOTS_URI => roots_resource(&read_roots, &write_roots),
            _ => Value::Null,
        })
        .await
        .map_err(|error| {
            McpError::invalid_params(format!("resource task failed: {error}"), None)
        })?;
        let text = serde_json::to_string(&value).unwrap_or_else(|_| value.to_string());
        Ok(ReadResourceResult::new(vec![ResourceContents::text(text, &request.uri)]).into())
    }

    async fn list_tools(
        &self,
        _request: Option<rmcp::model::PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, McpError> {
        let mut tools: Vec<Tool> = enabled_specs(self.allow_destructive)
            .iter()
            .map(|spec| {
                Tool::new(spec.tool, spec.about, Arc::new(schema_for(spec)))
                    .with_annotations(annotations_for(spec.tool))
            })
            .collect();
        tools.push(
            Tool::new(
                LIVE_CALL_TOOL,
                LIVE_CALL_ABOUT,
                Arc::new(live_call_schema()),
            )
            .with_annotations(live_annotations()),
        );
        Ok(ListToolsResult {
            tools,
            ..Default::default()
        })
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, McpError> {
        let name = request.name.as_ref();
        let fields = request.arguments.clone().unwrap_or_default();
        if destructive::is_destructive(name) {
            // Destructive work does blocking filesystem I/O; keep it off the
            // runtime thread like the live bridge request.
            let tool = name.to_owned();
            let read_roots = self.read_roots.clone();
            let pinned_write_dirs = self.pinned_write_dirs.clone();
            let allow_destructive = self.allow_destructive;
            let fields = fields.clone();
            let value = tokio::task::spawn_blocking(move || {
                for (root, dir) in pinned_write_dirs.iter() {
                    if !root_still_names(root, dir) {
                        return json!({
                            "ok": false,
                            "error": {
                                "code": "root_changed",
                                "message": "a configured write root no longer names the directory opened at startup; restart the agent",
                            }
                        });
                    }
                }
                let pinned_roots: Vec<PathBuf> = pinned_write_dirs
                    .iter()
                    .map(|(root, _)| root.clone())
                    .collect();
                destructive::execute(&tool, &fields, allow_destructive, &read_roots, &pinned_roots)
            })
            .await
            .map_err(|error| {
                McpError::invalid_params(format!("destructive task failed: {error}"), None)
            })?;
            let ok = value.get("ok").and_then(Value::as_bool).unwrap_or(false);
            let text = serde_json::to_string(&value).unwrap_or_else(|_| value.to_string());
            return Ok(if ok {
                CallToolResult::success(vec![ContentBlock::text(text)]).into()
            } else {
                CallToolResult::error(vec![ContentBlock::text(text)]).into()
            });
        }
        if name == LIVE_CALL_TOOL {
            let handshake = fields
                .get("handshake")
                .and_then(Value::as_str)
                .ok_or_else(|| McpError::invalid_params("handshake is required", None))?;
            let method = fields
                .get("method")
                .and_then(Value::as_str)
                .ok_or_else(|| McpError::invalid_params("method is required", None))?;
            if !LIVE_METHODS.contains(&method) {
                return Err(McpError::invalid_params("unknown live method", None));
            }
            let params = fields.get("params").cloned().unwrap_or_else(|| json!({}));
            // A configured root can be repointed after startup. Refuse the
            // handshake read unless every configured root still names the
            // directory opened at startup, so a pathname swap cannot redirect
            // the token read to another listener.
            for (root, dir) in self.read_roots.iter().zip(self.read_dirs.iter()) {
                if !root_still_names(root, dir) {
                    return Err(McpError::invalid_params(
                        "a configured read root no longer names the directory opened at startup; restart the agent",
                        None,
                    ));
                }
            }
            let files = RootFileIo::new(self.read_roots.as_slice(), &[]).map_err(|error| {
                McpError::invalid_params(format!("invalid read roots: {error}"), None)
            })?;
            let handshake_path = files
                .authorize_input(Path::new(handshake))
                .map_err(|error| {
                    McpError::invalid_params(
                        format!("handshake path is outside the configured read roots: {error}"),
                        None,
                    )
                })?;
            // Red: authorize_input followed by a separate path open let an
            // ancestor swap escape the read root, and a FIFO could block the
            // open before the size bound applied. Green: read_approved re-checks
            // the path against the roots and uses the handle-bound, non-blocking
            // regular-file reader.
            let contents = read_handshake_under_root(&files, &handshake_path)
                .map_err(|message| McpError::invalid_params(message, None))?;
            // The bridge read is blocking. Run it on the blocking pool so a
            // stalled editor cannot stop unrelated MCP requests on this runtime.
            let value = tokio::task::spawn_blocking({
                let method = method.to_owned();
                let params = params.clone();
                move || request_live(&contents, &method, &params)
            })
            .await
            .map_err(|error| {
                McpError::invalid_params(format!("bridge request task failed: {error}"), None)
            })?;
            // Red: a write that timed out was reported as invalid_params, which
            // tells the client its input was rejected and nothing was applied.
            // The editor may still apply a write that arrived before the reply
            // was lost. Green: report an unknown outcome for a timed-out write
            // instead of a parameter rejection.
            let value = match value {
                Ok(value) => value,
                Err(failure) => {
                    if is_live_write(method) && matches!(failure, LiveFailure::Unknown(_)) {
                        let payload = json!({
                            "ok": false,
                            "error": {
                                "code": "unknown_outcome",
                                "message": failure.message(),
                            },
                            "write_may_have_applied": true,
                        });
                        return Ok(CallToolResult::error(vec![ContentBlock::text(
                            payload.to_string(),
                        )])
                        .into());
                    }
                    return Err(McpError::invalid_params(failure.message().to_owned(), None));
                }
            };
            let ok = value.get("ok").and_then(Value::as_bool).unwrap_or(false);
            let text = serde_json::to_string(&value).unwrap_or_else(|_| value.to_string());
            return Ok(if ok {
                CallToolResult::success(vec![ContentBlock::text(text)]).into()
            } else {
                CallToolResult::error(vec![ContentBlock::text(text)]).into()
            });
        }
        let operation = operation_from_fields(name, &fields)
            .map_err(|message| McpError::invalid_params(message, None))?;
        // A headless operation renders and writes a document. Run it on the
        // blocking pool so a large render cannot stall unrelated MCP requests.
        let agent = self.agent.clone();
        let result = tokio::task::spawn_blocking(move || agent.run(operation))
            .await
            .map_err(|error| {
                McpError::invalid_params(format!("operation task failed: {error}"), None)
            })?;
        let value = match result {
            Ok(value) => CallToolResult::success(vec![ContentBlock::text(
                serde_json::to_string(&value).unwrap_or_else(|_| value.to_string()),
            )]),
            Err(error) => {
                let value = error.to_result(name);
                CallToolResult::error(vec![ContentBlock::text(
                    serde_json::to_string(&value).unwrap_or_else(|_| value.to_string()),
                )])
            }
        };
        Ok(value.into())
    }
}

pub(super) fn run_mcp(
    agent: Agent,
    read_roots: Vec<PathBuf>,
    write_roots: Vec<PathBuf>,
    allow_destructive: bool,
) -> Result<(), String> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| format!("cannot start tokio runtime: {error}"))?;
    // Open one handle per read root before serving. The document inventory
    // later enumerates through these handles, not through the path names.
    let read_dirs = read_roots
        .iter()
        .map(|root| {
            let canonical = fs::canonicalize(root)
                .map_err(|error| format!("cannot open read root {}: {error}", root.display()))?;
            Dir::open_ambient_dir(&canonical, cap_std::ambient_authority())
                .map_err(|error| format!("cannot open read root {error}"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let pinned_write_dirs = if allow_destructive {
        destructive::pin_write_roots(&write_roots)?
    } else {
        Vec::new()
    };
    runtime.block_on(async {
        let server = AgentServer {
            agent: Arc::new(agent),
            read_roots: Arc::new(read_roots),
            read_dirs: Arc::new(read_dirs),
            write_roots: Arc::new(write_roots),
            pinned_write_dirs: Arc::new(pinned_write_dirs),
            allow_destructive,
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
