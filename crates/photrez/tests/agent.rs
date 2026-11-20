use std::error::Error;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

use photrez::agent::Agent;
use serde_json::{Value, json};

const FIXTURE: &[u8] = include_bytes!("fixtures/bounded-raster.ptz");
static NEXT_WORKSPACE: AtomicU64 = AtomicU64::new(1);

struct Workspace {
    root: PathBuf,
}

impl Workspace {
    fn new() -> Result<Self, Box<dyn Error>> {
        let id = NEXT_WORKSPACE.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("photrez-agent-{}-{id}", std::process::id()));
        fs::create_dir_all(&root)?;
        Ok(Self { root })
    }

    fn path(&self, name: &str) -> PathBuf {
        self.root.join(name)
    }

    fn fixture(&self, name: &str) -> Result<PathBuf, Box<dyn Error>> {
        let path = self.path(name);
        fs::write(&path, FIXTURE)?;
        Ok(path)
    }

    fn root_arg(&self) -> String {
        self.root.to_string_lossy().into_owned()
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn agent(workspace: &Workspace) -> Result<Agent, Box<dyn Error>> {
    let root = std::slice::from_ref(&workspace.root);
    Ok(Agent::new(root, root)?)
}

fn error_code(result: &Value) -> &str {
    result
        .get("error")
        .and_then(|error| error.get("code"))
        .and_then(Value::as_str)
        .unwrap_or("MISSING_ERROR_CODE")
}

#[test]
fn inspect_reports_layers_and_process_local_version() -> Result<(), Box<dyn Error>> {
    let workspace = Workspace::new()?;
    let input = workspace.fixture("input.ptz")?;
    let result = agent(&workspace)?.inspect(&input)?;
    assert_eq!(result["document_id"], "bounded-raster-doc");
    assert_eq!(result["dimensions"]["width"], 2);
    assert_eq!(result["dimensions"]["height"], 1);
    assert_eq!(result["document_version"], 0);
    assert_eq!(result["layers"][0]["layer_id"], "raster-1");
    assert_eq!(result["layers"][0]["visible"], true);
    Ok(())
}

#[test]
fn set_visibility_writes_new_document_and_changes_pixels() -> Result<(), Box<dyn Error>> {
    let workspace = Workspace::new()?;
    let input = workspace.fixture("input.ptz")?;
    let output = workspace.path("hidden.ptz");
    let before = fs::read(&input)?;

    let result = agent(&workspace)?.set_layer_visibility(&input, "raster-1", false, &output)?;
    assert_eq!(result["ok"], true);
    assert_eq!(result["changed"], true);
    assert_eq!(result["document_version"], 1);
    assert_eq!(result["changes"][0]["from"], true);
    assert_eq!(result["changes"][0]["to"], false);
    assert_eq!(fs::read(&input)?, before);

    let reopened = agent(&workspace)?.inspect(&output)?;
    assert_eq!(reopened["layers"][0]["visible"], false);

    let agent = agent(&workspace)?;
    let original_png = workspace.path("original.png");
    let hidden_png = workspace.path("hidden.png");
    agent.render(&input, &original_png)?;
    agent.render(&output, &hidden_png)?;
    assert_ne!(fs::read(&original_png)?, fs::read(&hidden_png)?);
    Ok(())
}

#[test]
fn repeated_renders_of_the_same_input_have_equal_bytes() -> Result<(), Box<dyn Error>> {
    let workspace = Workspace::new()?;
    let input = workspace.fixture("input.ptz")?;
    let agent = agent(&workspace)?;
    let first = workspace.path("first.png");
    let second = workspace.path("second.png");
    agent.render(&input, &first)?;
    agent.render(&input, &second)?;
    assert_eq!(fs::read(&first)?, fs::read(&second)?);
    Ok(())
}

#[test]
fn already_set_value_is_idempotent_and_writes_output() -> Result<(), Box<dyn Error>> {
    let workspace = Workspace::new()?;
    let input = workspace.fixture("input.ptz")?;
    let output = workspace.path("same.ptz");
    let result = agent(&workspace)?.set_layer_visibility(&input, "raster-1", true, &output)?;
    assert_eq!(result["changed"], false);
    assert_eq!(result["document_version"], 0);
    assert_eq!(result["changes"].as_array().map(Vec::len), Some(0));
    assert!(output.is_file());
    Ok(())
}

#[test]
fn existing_output_is_refused_without_touching_it() -> Result<(), Box<dyn Error>> {
    let workspace = Workspace::new()?;
    let input = workspace.fixture("input.ptz")?;
    let output = workspace.path("taken.ptz");
    fs::write(&output, b"caller owned")?;
    let result = agent(&workspace)?
        .set_layer_visibility(&input, "raster-1", false, &output)
        .map_err(|error| error.to_result("set_layer_visibility"))
        .unwrap_err();
    assert_eq!(error_code(&result), "output_exists");
    assert_eq!(fs::read(&output)?, b"caller owned");
    Ok(())
}

#[test]
fn unknown_layer_and_paths_outside_roots_are_refused() -> Result<(), Box<dyn Error>> {
    let workspace = Workspace::new()?;
    let input = workspace.fixture("input.ptz")?;
    let output = workspace.path("unused.ptz");
    let agent = agent(&workspace)?;

    let unknown = agent
        .set_layer_visibility(&input, "missing", false, &output)
        .map_err(|error| error.to_result("set_layer_visibility"))
        .unwrap_err();
    assert_eq!(error_code(&unknown), "unknown_layer");

    let outside = std::env::temp_dir().join("photrez-agent-outside-input.ptz");
    let result = agent
        .inspect(&outside)
        .map_err(|error| error.to_result("inspect_document"))
        .unwrap_err();
    assert_eq!(error_code(&result), "path_outside_root");

    let outside_output = std::env::temp_dir().join("photrez-agent-outside.png");
    let _ = fs::remove_file(&outside_output);
    let result = agent
        .render(&input, &outside_output)
        .map_err(|error| error.to_result("render_document"))
        .unwrap_err();
    assert_eq!(error_code(&result), "path_outside_root");
    assert!(!outside_output.exists());
    Ok(())
}

#[test]
fn a_second_process_cannot_claim_the_same_destination() -> Result<(), Box<dyn Error>> {
    let workspace = Workspace::new()?;
    let input = workspace.fixture("input.ptz")?;
    let output = workspace.path("race.ptz");
    let binary = env!("CARGO_BIN_EXE_photrez-agent");
    let root = workspace.root_arg();
    let input_arg = input.to_string_lossy().into_owned();
    let output_arg = output.to_string_lossy().into_owned();
    let mut first = Command::new(binary)
        .args([
            "set-layer-visibility",
            "--read-root",
            &root,
            "--write-root",
            &root,
            "--layer",
            "raster-1",
            "--visible",
            "false",
            "--json",
            &input_arg,
            &output_arg,
        ])
        .spawn()?;
    assert!(first.wait()?.success());

    let second = Command::new(binary)
        .args([
            "set-layer-visibility",
            "--read-root",
            &root,
            "--write-root",
            &root,
            "--layer",
            "raster-1",
            "--visible",
            "true",
            "--json",
            &input_arg,
            &output_arg,
        ])
        .output()?;
    assert!(!second.status.success());
    let result: Value = serde_json::from_slice(&second.stdout)?;
    assert_eq!(error_code(&result), "output_exists");
    Ok(())
}

#[test]
fn mcp_client_discovers_tools_and_runs_a_scenario() -> Result<(), Box<dyn Error>> {
    let workspace = Workspace::new()?;
    let input = workspace.fixture("input.ptz")?;
    let root = workspace.root_arg();
    let input_value = input.to_string_lossy().into_owned();
    let mut child = Command::new(env!("CARGO_BIN_EXE_photrez-agent"))
        .args(["mcp", "--read-root", &root, "--write-root", &root])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;

    let requests = [
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2026-07-28","capabilities":{},"clientInfo":{"name":"test","version":"0"}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}),
        json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"inspect_document","arguments":{"path":input_value}}}),
        json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"no_such_tool","arguments":{}}}),
    ];
    {
        let mut stdin = child
            .stdin
            .take()
            .ok_or_else(|| std::io::Error::other("MCP stdin is not piped"))?;
        for request in &requests {
            writeln!(stdin, "{request}")?;
        }
    }

    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| std::io::Error::other("MCP stdout is not piped"))?;
    let mut responses = Vec::new();
    for line in BufReader::new(stdout).lines() {
        let line = line?;
        if line.is_empty() {
            continue;
        }
        responses.push(serde_json::from_str::<Value>(&line)?);
        if responses.len() == 4 {
            break;
        }
    }
    let _ = child.kill();
    let _ = child.wait();

    assert_eq!(responses.len(), 4);
    assert!(responses[0]["result"]["serverInfo"]["name"].is_string());
    let names: Vec<&str> = responses[1]["result"]["tools"]
        .as_array()
        .ok_or("tools array missing")?
        .iter()
        .map(|tool| tool["name"].as_str().unwrap_or(""))
        .collect();
    assert_eq!(
        names,
        vec![
            "inspect_document",
            "set_layer_visibility",
            "render_document"
        ]
    );
    assert!(responses[1]["result"]["tools"][0]["outputSchema"].is_null());
    assert_eq!(responses[2]["id"], 3);
    assert_eq!(responses[2]["result"]["isError"], false);
    assert_eq!(responses[3]["id"], 4);
    assert_eq!(responses[3]["error"]["code"], -32602);
    Ok(())
}

#[test]
fn render_refuses_an_existing_png() -> Result<(), Box<dyn Error>> {
    let workspace = Workspace::new()?;
    let input = workspace.fixture("input.ptz")?;
    let output = workspace.path("taken.png");
    fs::write(&output, b"caller owned")?;
    let result = agent(&workspace)?
        .render(&input, &output)
        .map_err(|error| error.to_result("render_document"))
        .unwrap_err();
    assert_eq!(error_code(&result), "output_exists");
    assert_eq!(fs::read(&output)?, b"caller owned");
    Ok(())
}
