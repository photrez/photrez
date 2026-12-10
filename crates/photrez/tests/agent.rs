use std::cell::RefCell;
use std::collections::HashMap;
use std::error::Error;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use photrez::agent::{Agent, Operation};
use serde_json::{Value, json};

const FIXTURE: &[u8] = include_bytes!("fixtures/bounded-raster.ptz");
static NEXT_WORKSPACE: AtomicU64 = AtomicU64::new(1);

// A live write must name the document from the last state read. Keep that id
// beside the session it came from so helpers never bind a write to another app.
thread_local! {
    static LIVE_DOC_IDS: RefCell<HashMap<String, String>> = RefCell::new(HashMap::new());
    static LIVE_GENERATIONS: RefCell<HashMap<String, u64>> = RefCell::new(HashMap::new());
}

fn is_live_write(method: &str) -> bool {
    !matches!(
        method,
        "state" | "viewport_state" | "viewport-state" | "ui-snapshot" | "ui_snapshot"
    )
}

// Mirror of the challenge proof used by the agent and the editor bridge. A
// fake bridge uses it to answer the challenge before the client sends a write.
fn challenge_answer(token: &str, nonce: &str) -> String {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    let mut hasher = DefaultHasher::new();
    token.hash(&mut hasher);
    nonce.hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

fn remember_document_id(key: &str, value: &Value) {
    if let Some(id) = value["result"]["document_id"].as_str() {
        LIVE_DOC_IDS.with(|ids| {
            ids.borrow_mut().insert(key.to_owned(), id.to_owned());
        });
    }
    // The same state read fixes the generation that later writes must carry.
    if let Some(generation) = value["result"]["session_generation"].as_u64() {
        LIVE_GENERATIONS.with(|entries| {
            entries.borrow_mut().insert(key.to_owned(), generation);
        });
    }
}

fn remembered_document_id(key: &str) -> Option<String> {
    LIVE_DOC_IDS.with(|ids| ids.borrow().get(key).cloned())
}

fn remembered_generation(key: &str) -> Option<u64> {
    LIVE_GENERATIONS.with(|entries| entries.borrow().get(key).copied())
}

// Red: read_until/read_line on the test thread hung when a server never
// answered. Green: a worker thread parses stdout into a channel; the receiver
// applies a deadline, kills the child, and names the pending request id.
const MCP_RESPONSE_TIMEOUT: Duration = Duration::from_secs(30);
// Red: one transport call could block for 30s after a readiness helper's own
// deadline, so a late snapshot still counted as a usable tree. Green: every
// live call carries an absolute deadline and each read uses the time left.
const LIVE_REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
fn live_deadline() -> std::time::Instant {
    std::time::Instant::now() + LIVE_REQUEST_TIMEOUT
}
type ResponseLines = mpsc::Receiver<Result<Value, String>>;

/// Kills and reaps the MCP child on every exit path, including an early `?`
/// after a bad reply. Dropping `std::process::Child` alone does not reap it.
struct ReapChild(std::process::Child);

impl std::ops::Deref for ReapChild {
    type Target = std::process::Child;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl std::ops::DerefMut for ReapChild {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

impl Drop for ReapChild {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn spawn_response_reader(stdout: std::process::ChildStdout) -> ResponseLines {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut reader = BufReader::new(stdout);
        loop {
            let mut bytes = Vec::new();
            let read = match reader.read_until(b'\n', &mut bytes) {
                Ok(read) => read,
                Err(error) => {
                    let _ = tx.send(Err(format!("cannot read MCP response: {error}")));
                    break;
                }
            };
            if read == 0 {
                break;
            }
            let text = String::from_utf8_lossy(&bytes);
            let text = text.trim();
            if text.is_empty() {
                continue;
            }
            let parsed = serde_json::from_str::<Value>(text)
                .map_err(|error| format!("invalid MCP response {text}: {error}"));
            if tx.send(parsed).is_err() {
                break;
            }
        }
    });
    rx
}

fn mcp_response_timeout(pending_id: u64, child: &mut std::process::Child) -> Box<dyn Error> {
    let _ = child.kill();
    let _ = child.wait();
    format!("timed out waiting for MCP response to request {pending_id}").into()
}

fn next_response(
    lines: &ResponseLines,
    child: &mut std::process::Child,
    pending_id: u64,
    timeout: Duration,
) -> Result<Value, Box<dyn Error>> {
    match lines.recv_timeout(timeout) {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(message)) => Err(message.into()),
        Err(mpsc::RecvTimeoutError::Disconnected) => {
            Err(format!("MCP stdout closed before request {pending_id} was answered").into())
        }
        Err(mpsc::RecvTimeoutError::Timeout) => Err(mcp_response_timeout(pending_id, child)),
    }
}

/// Wait for one reply under a deadline. Replies for other ids are dropped;
/// callers that expect several ids use `collect_replies`.
fn await_reply(
    lines: &ResponseLines,
    child: &mut ReapChild,
    id: u64,
    timeout: Duration,
) -> Result<Value, Box<dyn Error>> {
    let deadline = std::time::Instant::now() + timeout;
    loop {
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        if remaining.is_zero() {
            return Err(mcp_response_timeout(id, child));
        }
        let value = next_response(lines, child, id, remaining)?;
        if value["id"].as_u64() == Some(id) {
            return Ok(value);
        }
    }
}

/// Collect the expected replies by id under one deadline. Unmatched replies
/// are dropped because no caller needs them.
fn collect_replies(
    lines: &ResponseLines,
    child: &mut ReapChild,
    expected: &[u64],
    timeout: Duration,
) -> Result<HashMap<u64, Value>, Box<dyn Error>> {
    let deadline = std::time::Instant::now() + timeout;
    let mut by_id = HashMap::new();
    while let Some(pending) = expected.iter().copied().find(|id| !by_id.contains_key(id)) {
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        if remaining.is_zero() {
            return Err(mcp_response_timeout(pending, child));
        }
        let value = next_response(lines, child, pending, remaining)?;
        if let Some(id) = value["id"].as_u64()
            && expected.contains(&id)
        {
            by_id.insert(id, value);
        }
    }
    Ok(by_id)
}

/// macOS keeps the temp directory behind a symbolic link. The agent rejects
/// symlinked ancestors, so every test path starts from the resolved directory.
fn temp_root() -> PathBuf {
    let root = std::env::temp_dir();
    fs::canonicalize(&root).unwrap_or(root)
}

struct Workspace {
    root: PathBuf,
}

impl Workspace {
    fn new() -> Result<Self, Box<dyn Error>> {
        // Red: create_dir_all adopted another run's leftover directory. Green:
        // create_dir claims a fresh name and skips names already taken.
        loop {
            let id = NEXT_WORKSPACE.fetch_add(1, Ordering::Relaxed);
            let root = temp_root().join(format!("photrez-agent-{}-{id}", std::process::id()));
            match fs::create_dir(&root) {
                Ok(()) => {
                    // macOS exposes the temp directory through a symbolic link.
                    // The file boundary rejects symlinked ancestors, so hand
                    // the agent a real path.
                    let root = fs::canonicalize(&root).unwrap_or(root);
                    return Ok(Self { root });
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error.into()),
            }
        }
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

/// A live UI snapshot needs a rendered accessibility tree. The macOS runner
/// truncates the large debug tree, so that platform is skipped explicitly; the
/// in-process tests cover the same catalog logic there. Every other runner is
/// expected to present a tree, so this helper waits for a usable snapshot up
/// to a deadline and fails when none arrives.
fn live_a11y_ready(handshake: &Value) -> Result<bool, Box<dyn Error>> {
    // Headless CI runners on macOS and Linux have no assistive-technology
    // bus for GPUI to publish a tree. The in-process tests cover the catalog
    // logic there. Windows runners present a tree and must still pass.
    if cfg!(target_os = "macos") || cfg!(target_os = "linux") {
        return Ok(false);
    }
    // Red: one early `ui_unavailable` reply was read as a permanent skip, and a
    // snapshot could arrive after the deadline and still count as ready. Green:
    // pass the readiness deadline to the transport, retry until a usable tree
    // arrives before it, then fail instead of skipping silently.
    // Red: a 10s local deadline expired while headless GPU startup on Linux
    // was still building the first tree. Green: reuse the transport deadline
    // so readiness waits up to LIVE_REQUEST_TIMEOUT and then fails bounded.
    let deadline = live_deadline();
    loop {
        let response = live_request(
            handshake,
            raw_body(handshake, "ui-snapshot", json!({})),
            deadline,
        )?;
        match response["error"]["code"].as_str() {
            Some("ui_unavailable") => {}
            Some(code) => return Err(format!("unexpected ui-snapshot error: {code}").into()),
            None if response["ok"] == true => return Ok(true),
            None => {}
        }
        if std::time::Instant::now() >= deadline {
            return Err("no usable accessibility tree before deadline".into());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// `ui-snapshot` only carries a tree when the platform publishes one. Callers
/// gate only the snapshot assertions on this, so bridge checks still run on
/// the headless Linux and macOS runners.
fn optional_ui_snapshot(handshake: &Value, a11y: bool) -> Result<Option<Value>, Box<dyn Error>> {
    if !a11y {
        return Ok(None);
    }
    Ok(Some(live_request(
        handshake,
        raw_body(handshake, "ui-snapshot", json!({})),
        live_deadline(),
    )?))
}

fn layer<'a>(document: &'a Value, id: &str) -> Result<&'a Value, Box<dyn Error>> {
    document["layers"]
        .as_array()
        .ok_or("layers is not an array")?
        .iter()
        .find(|entry| entry["layer_id"] == id)
        .ok_or_else(|| format!("layer {id} missing").into())
}

fn shape_document(path: &Path) -> Result<(), Box<dyn Error>> {
    let document = json!({
        "format": "photrez-ptz",
        "version": 3,
        "id": "shape-doc",
        "name": "Shape document",
        "width": 8,
        "height": 8,
        "layers": [{
            "id": "shape-1",
            "name": "Shape",
            "type": "shape",
            "visible": true,
            "opacity": 1.0,
            "locked": false,
            "blendMode": "normal",
            "transform": {"x": 0.0, "y": 0.0, "scaleX": 1.0, "scaleY": 1.0, "rotation": 0.0, "flipH": false, "flipV": false},
            "width": 8,
            "height": 8,
            "shapeParams": {
                "kind": "rect",
                "width": 8.0,
                "height": 8.0,
                "radius": 0.0,
                "fill": {"kind": "solid", "color": "#FF0000"},
                "stroke": {"enabled": false, "color": "#000000", "width": 0.0},
                "arrowHead": false,
            },
        }],
    });
    let mut writer = zip::ZipWriter::new(fs::File::create(path)?);
    writer.start_file("document.json", zip::write::SimpleFileOptions::default())?;
    writer.write_all(document.to_string().as_bytes())?;
    writer.finish()?;
    Ok(())
}

fn live_mutate(
    handshake: &Value,
    method: &str,
    mut params: Value,
    version: u64,
) -> Result<(Value, u64), Box<dyn Error>> {
    // A write binds to the last state read, so refresh it the way the
    // documented workflow does. A caller that threaded a stale version fails
    // here instead of relying on the bridge's older, looser check.
    let state = live_request(
        handshake,
        raw_body(handshake, "state", json!({})),
        live_deadline(),
    )?;
    let current = state["result"]["document_version"]
        .as_u64()
        .ok_or("version missing")?;
    assert_eq!(current, version, "{method}: caller version is stale");
    params["expected_version"] = json!(current);
    let result = live_request(
        handshake,
        raw_body(handshake, method, params),
        live_deadline(),
    )?;
    assert_eq!(result["ok"], true, "{method}: {result}");
    assert_eq!(result["result"]["changed"], true, "{method}");
    let next = result["result"]["document_version"]
        .as_u64()
        .ok_or("version missing")?;
    Ok((result, next))
}

fn live_layer<'a>(doc: &'a Value, id: &str) -> Result<&'a Value, Box<dyn Error>> {
    doc["result"]["layers"]
        .as_array()
        .and_then(|layers| layers.iter().find(|layer| layer["layer_id"] == id))
        .ok_or_else(|| format!("layer {id} missing").into())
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

    let outside = temp_root().join("photrez-agent-outside-input.ptz");
    let result = agent
        .inspect(&outside)
        .map_err(|error| error.to_result("inspect_document"))
        .unwrap_err();
    assert_eq!(error_code(&result), "path_outside_root");

    let outside_workspace = Workspace::new()?;
    let outside_output = outside_workspace.path("outside.png");
    let sentinel = b"caller owned sentinel";
    fs::write(&outside_output, sentinel)?;
    let result = agent
        .render(&input, &outside_output)
        .map_err(|error| error.to_result("render_document"))
        .unwrap_err();
    assert_eq!(error_code(&result), "path_outside_root");
    assert_eq!(fs::read(&outside_output)?, sentinel);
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
    let mut child = ReapChild(
        Command::new(env!("CARGO_BIN_EXE_photrez-agent"))
            .args([
                "mcp",
                "--read-root",
                &root,
                "--write-root",
                &root,
                "--allow-destructive",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?,
    );

    let requests = [
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2026-07-28","capabilities":{},"clientInfo":{"name":"test","version":"0"}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}),
        json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"inspect_document","arguments":{"path":input_value}}}),
        json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"no_such_tool","arguments":{}}}),
        json!({"jsonrpc":"2.0","id":5,"method":"resources/list","params":{}}),
        json!({"jsonrpc":"2.0","id":6,"method":"resources/read","params":{"uri":"photrez://documents"}}),
        json!({"jsonrpc":"2.0","id":7,"method":"resources/read","params":{"uri":"photrez://commands"}}),
        json!({"jsonrpc":"2.0","id":8,"method":"resources/read","params":{"uri":"photrez://does-not-exist"}}),
        json!({"jsonrpc":"2.0","id":9,"method":"resources/read","params":{"uri":"photrez://capabilities"}}),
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
    // Red: nine replies were read by arrival position, so a concurrent reply
    // could shift every later assertion to the wrong request, and a stalled
    // child blocked the test forever. Green: replies are keyed by JSON-RPC id
    // and read under one deadline; the guard reaps the child on every exit.
    let lines = spawn_response_reader(stdout);
    let by_id = collect_replies(
        &lines,
        &mut child,
        &[1, 2, 3, 4, 5, 6, 7, 8, 9],
        MCP_RESPONSE_TIMEOUT,
    )?;

    assert_eq!(by_id.len(), 9);
    let reply = |id: u64| -> Result<&Value, Box<dyn Error>> {
        by_id
            .get(&id)
            .ok_or_else(|| format!("missing reply for id {id}").into())
    };
    assert!(reply(1)?["result"]["serverInfo"]["name"].is_string());
    let names: Vec<&str> = reply(2)?["result"]["tools"]
        .as_array()
        .ok_or("tools array missing")?
        .iter()
        .map(|tool| tool["name"].as_str().unwrap_or(""))
        .collect();
    assert_eq!(
        names,
        vec![
            "inspect_document",
            "save_document",
            "set_layer_visibility",
            "set_layer_opacity",
            "rename_layer",
            "reorder_layer",
            "set_layer_locked",
            "set_layer_blend_mode",
            "set_background_flag",
            "delete_layer",
            "add_layer",
            "transform_layer",
            "set_layer_adjustment",
            "clear_layer_adjustment",
            "resize_canvas",
            "crop_canvas",
            "select_all",
            "clear_selection",
            "set_selection",
            "set_layers_visibility",
            "set_layers_opacity",
            "set_layers_locked",
            "set_layers_blend_mode",
            "duplicate_layer",
            "merge_down",
            "merge_selected",
            "flatten",
            "rasterize_layer",
            "apply_basic_adjustment",
            "apply_crop",
            "render_document",
            "duplicate_layers",
            "delete_layers",
            "invert_selection",
            "prepare_destructive",
            "delete_file",
            "overwrite_file",
            "restore_quarantine",
            "add_text_layer",
            "add_shape_layer",
            "create_document",
            "add_image_layer",
            "paint_gradient",
            "live_call",
        ]
    );
    let tools = reply(2)?["result"]["tools"]
        .as_array()
        .ok_or("tools array missing")?;
    for name in ["duplicate_layers", "delete_layers"] {
        let tool = tools
            .iter()
            .find(|tool| tool["name"] == name)
            .ok_or_else(|| format!("tool {name} missing"))?;
        assert_eq!(
            tool["inputSchema"]["properties"]["layer_ids"]["type"],
            "array"
        );
        assert!(
            tool["inputSchema"]["required"]
                .as_array()
                .is_some_and(|required| required.iter().any(|field| field == "layer_ids"))
        );
    }
    let duplicate = tools
        .iter()
        .find(|tool| tool["name"] == "duplicate_layers")
        .ok_or("duplicate_layers tool missing")?;
    assert_eq!(
        duplicate["inputSchema"]["properties"]["new_layer_ids"]["type"],
        "array"
    );
    let invert = tools
        .iter()
        .find(|tool| tool["name"] == "invert_selection")
        .ok_or("invert_selection tool missing")?;
    assert_eq!(
        invert["inputSchema"]["properties"]["path"]["type"],
        "string"
    );
    assert_eq!(
        invert["inputSchema"]["properties"]["output_path"]["type"],
        "string"
    );
    let shape = tools
        .iter()
        .find(|tool| tool["name"] == "add_shape_layer")
        .ok_or("add_shape_layer tool missing")?;
    assert_eq!(
        shape["inputSchema"]["properties"]["fill_gradient"]["type"],
        "object"
    );
    assert!(
        shape["inputSchema"]["required"]
            .as_array()
            .is_some_and(|required| !required.iter().any(|field| field == "fill_gradient"))
    );
    let text_tool = tools
        .iter()
        .find(|tool| tool["name"] == "add_text_layer")
        .ok_or("add_text_layer tool missing")?;
    for field in [
        "stroke_width",
        "stroke_color",
        "stroke_align",
        "underline",
        "strikethrough",
        "uppercase",
    ] {
        assert!(
            text_tool["inputSchema"]["properties"][field] != serde_json::Value::Null,
            "add_text_layer schema missing {field}"
        );
    }
    let gradient_tool = tools
        .iter()
        .find(|tool| tool["name"] == "paint_gradient")
        .ok_or("paint_gradient tool missing")?;
    assert_eq!(
        gradient_tool["inputSchema"]["properties"]["gradient"]["type"],
        "object"
    );
    let crop_tool = tools
        .iter()
        .find(|tool| tool["name"] == "apply_crop")
        .ok_or("apply_crop tool missing")?;
    for field in [
        "rotation",
        "target_width",
        "target_height",
        "delete_cropped_pixels",
        "fill_background",
    ] {
        assert!(
            crop_tool["inputSchema"]["properties"][field] != serde_json::Value::Null,
            "apply_crop schema missing {field}"
        );
    }
    let annotation = |name: &str| -> Result<Value, Box<dyn Error>> {
        Ok(tools
            .iter()
            .find(|tool| tool["name"] == name)
            .ok_or_else(|| format!("tool {name} missing"))?["annotations"]
            .clone())
    };
    let inspect = annotation("inspect_document")?;
    assert_eq!(inspect["readOnlyHint"], true);
    assert_eq!(inspect["destructiveHint"], false);
    assert_eq!(inspect["idempotentHint"], false);
    assert_eq!(inspect["openWorldHint"], false);
    let crop = annotation("apply_crop")?;
    assert_eq!(crop["readOnlyHint"], false);
    assert_eq!(crop["destructiveHint"], true);
    assert_eq!(crop["idempotentHint"], false);
    let visibility = annotation("set_layer_visibility")?;
    assert_eq!(visibility["destructiveHint"], false);
    assert_eq!(visibility["idempotentHint"], true);
    let live = annotation("live_call")?;
    assert_eq!(live["readOnlyHint"], false);
    assert_eq!(live["destructiveHint"], true);
    assert_eq!(live["idempotentHint"], false);
    assert_eq!(live["openWorldHint"], false);
    let live_tool = tools
        .iter()
        .find(|tool| tool["name"] == "live_call")
        .ok_or("live_call tool missing")?;
    assert_eq!(
        live_tool["inputSchema"]["properties"]["method"]["type"],
        "string"
    );
    assert!(
        live_tool["inputSchema"]["properties"]["method"]["enum"]
            .as_array()
            .is_some_and(|methods| methods.len() == 24)
    );
    assert!(reply(2)?["result"]["tools"][0]["outputSchema"].is_null());
    assert_eq!(
        reply(2)?["result"]["tools"][3]["inputSchema"]["properties"]["opacity"]["type"],
        "number"
    );
    assert_eq!(reply(3)?["id"], 3);
    assert_eq!(reply(3)?["result"]["isError"], false);
    assert_eq!(reply(4)?["id"], 4);
    assert_eq!(reply(4)?["error"]["code"], -32602);

    let resource_uris: Vec<&str> = reply(5)?["result"]["resources"]
        .as_array()
        .ok_or("resources array missing")?
        .iter()
        .map(|resource| resource["uri"].as_str().unwrap_or(""))
        .collect();
    assert_eq!(
        resource_uris,
        vec![
            "photrez://documents",
            "photrez://commands",
            "photrez://capabilities",
            "photrez://roots",
        ]
    );
    let document_text = reply(6)?["result"]["contents"][0]["text"]
        .as_str()
        .ok_or("resource text missing")?;
    let inventory: Value = serde_json::from_str(document_text)?;
    assert!(
        inventory["documents"]
            .as_array()
            .ok_or("inventory documents missing")?
            .iter()
            .any(|entry| entry["path"].as_str().unwrap_or("").ends_with("input.ptz"))
    );

    let command_text = reply(7)?["result"]["contents"][0]["text"]
        .as_str()
        .ok_or("command catalog text missing")?;
    let catalog: Value = serde_json::from_str(command_text)?;
    // The catalog counts the enabled tools plus live_call, matching tools/list.
    assert_eq!(catalog["count"], 44);
    assert_eq!(reply(8)?["id"], 8);
    assert_eq!(reply(8)?["error"]["code"], -32602);
    let capabilities_text = reply(9)?["result"]["contents"][0]["text"]
        .as_str()
        .ok_or("capabilities text missing")?;
    let capabilities: Value = serde_json::from_str(capabilities_text)?;
    assert_eq!(capabilities["session"], true);
    assert_eq!(capabilities["live_transport"], "loopback");
    assert_eq!(
        capabilities["live_methods"].as_array().map(Vec::len),
        Some(24)
    );
    Ok(())
}

#[test]
fn layer_metadata_operations_round_trip() -> Result<(), Box<dyn Error>> {
    let workspace = Workspace::new()?;
    let input = workspace.fixture("input.ptz")?;
    let agent = agent(&workspace)?;
    let out = |name: &str| workspace.path(name);

    agent.run(Operation::SetLayerOpacity {
        path: input.clone(),
        layer_id: "raster-1".into(),
        opacity: 0.4,
        output: out("opacity.ptz"),
    })?;
    agent.run(Operation::RenameLayer {
        path: out("opacity.ptz"),
        layer_id: "raster-1".into(),
        name: "Renamed".into(),
        output: out("rename.ptz"),
    })?;
    agent.run(Operation::SetLayerLocked {
        path: out("rename.ptz"),
        layer_id: "raster-1".into(),
        lock: "position".into(),
        locked: true,
        output: out("lock.ptz"),
    })?;
    agent.run(Operation::SetLayerBlendMode {
        path: out("lock.ptz"),
        layer_id: "raster-1".into(),
        mode: "multiply".into(),
        output: out("blend.ptz"),
    })?;
    agent.run(Operation::SetBackgroundFlag {
        path: out("blend.ptz"),
        layer_id: "raster-1".into(),
        output: out("background.ptz"),
    })?;

    let document = agent.inspect(&out("background.ptz"))?;
    let result = layer(&document, "raster-1")?;
    assert_eq!(result["name"], "Renamed");
    assert_eq!(result["opacity"], 0.4);
    assert_eq!(result["blend_mode"], "multiply");
    assert_eq!(result["is_background"], true);

    let idempotent = agent.run(Operation::SetLayerBlendMode {
        path: out("background.ptz"),
        layer_id: "raster-1".into(),
        mode: "multiply".into(),
        output: out("blend-again.ptz"),
    })?;
    assert_eq!(idempotent["changed"], false);
    Ok(())
}

#[test]
fn text_and_shape_layers_round_trip() -> Result<(), Box<dyn Error>> {
    let workspace = Workspace::new()?;
    let input = workspace.fixture("input.ptz")?;
    let original = fs::read(&input)?;
    let agent = agent(&workspace)?;
    let out = |name: &str| workspace.path(name);

    let text = out("text.ptz");
    let result = agent.run(Operation::AddTextLayer {
        stroke_width: None,
        stroke_color: None,
        stroke_align: None,
        underline: None,
        strikethrough: None,
        uppercase: None,
        path: input.clone(),
        layer_id: "title".into(),
        name: "Title".into(),
        width: 64.0,
        height: 16.0,
        x: 1.0,
        y: 2.0,
        content: "Subscribe".into(),
        font_family: "Inter".into(),
        font_size: 12.0,
        color: "#FFFFFF".into(),
        font_weight: None,
        font_style: None,
        align: None,
        line_height: None,
        letter_spacing: None,
        box_mode: None,
        box_width: None,
        box_height: None,
        output: text.clone(),
    })?;
    assert_eq!(result["ok"], true, "{result}");
    assert_eq!(result["changed"], true);
    let text_doc = agent.inspect(&text)?;
    assert_eq!(result["document_version"], 1);
    assert_eq!(text_doc["document_version"], 0);
    let title = layer(&text_doc, "title")?;
    assert_eq!(title["layer_type"], "text");
    assert_eq!(title["text_data"]["content"], "Subscribe");
    assert_eq!(title["text_data"]["fontSize"], 12.0);

    let shape = out("shape.ptz");
    let result = agent.run(Operation::AddShapeLayer {
        fill_gradient: None,
        path: text.clone(),
        layer_id: "badge".into(),
        name: "Badge".into(),
        width: 16.0,
        height: 16.0,
        x: 3.0,
        y: 4.0,
        kind: "ellipse".into(),
        radius: None,
        fill_color: Some("#FF0000".into()),
        stroke_color: None,
        stroke_width: None,
        stroke_enabled: None,
        arrow_head: None,
        output: shape.clone(),
    })?;
    assert_eq!(result["ok"], true, "{result}");
    assert_eq!(result["document_version"], 1);
    let shape_doc = agent.inspect(&shape)?;
    let badge = layer(&shape_doc, "badge")?;
    assert_eq!(badge["layer_type"], "shape");
    assert_eq!(badge["shape_params"]["kind"], "ellipse");
    assert_eq!(badge["shape_params"]["fill"]["color"], "#FF0000");

    let resized = out("thumbnail-doc.ptz");
    agent.run(Operation::ResizeCanvas {
        path: shape.clone(),
        width: 1280.0,
        height: 720.0,
        output: resized.clone(),
    })?;
    let rendered = agent.run(Operation::Render {
        path: resized,
        output: out("thumbnail.png"),
    })?;
    assert_eq!(rendered["ok"], true);
    let base_render = agent.run(Operation::Render {
        path: input.clone(),
        output: out("base.png"),
    })?;
    assert_eq!(base_render["ok"], true);
    assert_ne!(fs::read(out("thumbnail.png"))?, fs::read(out("base.png"))?);

    let duplicate = agent
        .run(Operation::AddTextLayer {
            stroke_width: None,
            stroke_color: None,
            stroke_align: None,
            underline: None,
            strikethrough: None,
            uppercase: None,
            path: text.clone(),
            layer_id: "title".into(),
            name: "Duplicate".into(),
            width: 8.0,
            height: 8.0,
            x: 0.0,
            y: 0.0,
            content: "No".into(),
            font_family: "Inter".into(),
            font_size: 8.0,
            color: "#000000".into(),
            font_weight: None,
            font_style: None,
            align: None,
            line_height: None,
            letter_spacing: None,
            box_mode: None,
            box_width: None,
            box_height: None,
            output: out("duplicate-id.ptz"),
        })
        .map_err(|error| error.to_result("add_text_layer"))
        .unwrap_err();
    assert_eq!(error_code(&duplicate), "invalid_input");

    let invalid = agent
        .run(Operation::AddShapeLayer {
            fill_gradient: None,
            path: text,
            layer_id: "invalid".into(),
            name: "Invalid".into(),
            width: 8.0,
            height: 8.0,
            x: 0.0,
            y: 0.0,
            kind: "unknown".into(),
            radius: None,
            fill_color: None,
            stroke_color: None,
            stroke_width: None,
            stroke_enabled: None,
            arrow_head: None,
            output: out("invalid-kind.ptz"),
        })
        .map_err(|error| error.to_result("add_shape_layer"))
        .unwrap_err();
    assert_eq!(error_code(&invalid), "invalid_input");

    let outside = temp_root().join("photrez-agent-outside-text.ptz");
    let result = agent
        .run(Operation::AddTextLayer {
            stroke_width: None,
            stroke_color: None,
            stroke_align: None,
            underline: None,
            strikethrough: None,
            uppercase: None,
            path: outside,
            layer_id: "outside".into(),
            name: "Outside".into(),
            width: 8.0,
            height: 8.0,
            x: 0.0,
            y: 0.0,
            content: "No".into(),
            font_family: "Inter".into(),
            font_size: 8.0,
            color: "#000000".into(),
            font_weight: None,
            font_style: None,
            align: None,
            line_height: None,
            letter_spacing: None,
            box_mode: None,
            box_width: None,
            box_height: None,
            output: out("outside-text-output.ptz"),
        })
        .map_err(|error| error.to_result("add_text_layer"))
        .unwrap_err();
    assert_eq!(error_code(&result), "path_outside_root");

    let taken = out("taken-shape.ptz");
    fs::write(&taken, b"caller owned")?;
    let result = agent
        .run(Operation::AddShapeLayer {
            fill_gradient: None,
            path: shape,
            layer_id: "taken".into(),
            name: "Taken".into(),
            width: 8.0,
            height: 8.0,
            x: 0.0,
            y: 0.0,
            kind: "rect".into(),
            radius: None,
            fill_color: None,
            stroke_color: None,
            stroke_width: None,
            stroke_enabled: None,
            arrow_head: None,
            output: taken,
        })
        .map_err(|error| error.to_result("add_shape_layer"))
        .unwrap_err();
    assert_eq!(error_code(&result), "output_exists");
    assert_eq!(fs::read(&input)?, original);
    Ok(())
}

#[test]
fn styled_text_layers_round_trip() -> Result<(), Box<dyn Error>> {
    let workspace = Workspace::new()?;
    let input = workspace.fixture("input.ptz")?;
    let original = fs::read(&input)?;
    let agent = agent(&workspace)?;

    let styled = workspace.path("styled.ptz");
    let result = match agent.run(Operation::AddTextLayer {
        stroke_width: None,
        stroke_color: None,
        stroke_align: None,
        underline: None,
        strikethrough: None,
        uppercase: None,
        path: input.clone(),
        layer_id: "styled".into(),
        name: "Styled".into(),
        width: 160.0,
        height: 80.0,
        x: 4.0,
        y: 6.0,
        content: "Alpha Beta Gamma".into(),
        font_family: "Inter".into(),
        font_size: 16.0,
        color: "#FFFFFF".into(),
        font_weight: Some(700.0),
        font_style: Some("italic".into()),
        align: None,
        line_height: None,
        letter_spacing: None,
        box_mode: Some("area".into()),
        box_width: Some(160.0),
        box_height: Some(80.0),
        output: styled.clone(),
    }) {
        Ok(result) => result,
        Err(error) => panic!(
            "add_text_layer refused styled text: {}",
            error.to_result("add_text_layer")
        ),
    };
    assert_eq!(result["ok"], true, "{result}");
    assert_eq!(result["changed"], true);
    assert_eq!(result["document_version"], 1);
    let document = agent.inspect(&styled)?;
    let title = layer(&document, "styled")?;
    assert_eq!(title["text_data"]["fontWeight"], 700.0);
    assert_eq!(title["text_data"]["fontStyle"], "italic");
    assert_eq!(title["text_data"]["boxMode"], "area");
    assert_eq!(title["text_data"]["boxWidth"], 160.0);
    assert_eq!(title["text_data"]["boxHeight"], 80.0);
    assert_eq!(fs::read(&input)?, original, "the source document changed");

    let plain = workspace.path("plain.ptz");
    agent.run(Operation::AddTextLayer {
        stroke_width: None,
        stroke_color: None,
        stroke_align: None,
        underline: None,
        strikethrough: None,
        uppercase: None,
        path: input.clone(),
        layer_id: "styled".into(),
        name: "Styled".into(),
        width: 160.0,
        height: 80.0,
        x: 4.0,
        y: 6.0,
        content: "Alpha Beta Gamma".into(),
        font_family: "Inter".into(),
        font_size: 16.0,
        color: "#FFFFFF".into(),
        font_weight: None,
        font_style: None,
        align: None,
        line_height: None,
        letter_spacing: None,
        box_mode: None,
        box_width: None,
        box_height: None,
        output: plain.clone(),
    })?;

    let styled_canvas = workspace.path("styled-canvas.ptz");
    let plain_canvas = workspace.path("plain-canvas.ptz");
    agent.run(Operation::ResizeCanvas {
        path: styled,
        width: 256.0,
        height: 128.0,
        output: styled_canvas.clone(),
    })?;
    agent.run(Operation::ResizeCanvas {
        path: plain,
        width: 256.0,
        height: 128.0,
        output: plain_canvas.clone(),
    })?;
    let styled_png = workspace.path("styled.png");
    let plain_png = workspace.path("plain.png");
    assert_eq!(
        agent.run(Operation::Render {
            path: styled_canvas,
            output: styled_png.clone(),
        })?["ok"],
        true
    );
    assert_eq!(
        agent.run(Operation::Render {
            path: plain_canvas,
            output: plain_png.clone(),
        })?["ok"],
        true
    );
    assert_ne!(
        fs::read(styled_png)?,
        fs::read(plain_png)?,
        "styled text rendered identically to plain text"
    );
    Ok(())
}

#[test]
fn text_stroke_and_decorations_round_trip() -> Result<(), Box<dyn Error>> {
    let workspace = Workspace::new()?;
    let input = workspace.fixture("input.ptz")?;
    let original = fs::read(&input)?;
    let agent = agent(&workspace)?;
    let out = |name: &str| workspace.path(name);

    let styled = out("styled-text.ptz");
    let result = agent.run(Operation::AddTextLayer {
        path: input.clone(),
        layer_id: "styled".into(),
        name: "Styled".into(),
        width: 220.0,
        height: 80.0,
        x: 4.0,
        y: 6.0,
        content: "stroke and decor".into(),
        font_family: "Inter".into(),
        font_size: 32.0,
        color: "#FFFFFF".into(),
        font_weight: None,
        font_style: None,
        align: None,
        line_height: None,
        letter_spacing: None,
        box_mode: None,
        box_width: None,
        box_height: None,
        stroke_width: Some(4.0),
        stroke_color: Some("#FF0000".into()),
        stroke_align: Some("inside".into()),
        underline: Some(true),
        strikethrough: Some(true),
        uppercase: Some(true),
        output: styled.clone(),
    });
    let result = match result {
        Ok(result) => result,
        Err(error) => panic!(
            "add_text_layer refused stroke: {}",
            error.to_result("add_text_layer")
        ),
    };
    assert_eq!(result["ok"], true, "{result}");
    assert_eq!(result["changed"], true);
    assert_eq!(result["document_version"], 1);

    let document = agent.inspect(&styled)?;
    let text = layer(&document, "styled")?;
    assert_eq!(text["text_data"]["stroke"]["width"], 4.0);
    assert_eq!(text["text_data"]["stroke"]["color"], "#FF0000");
    assert_eq!(text["text_data"]["stroke"]["align"], "inside");
    assert_eq!(text["text_data"]["underline"], true);
    assert_eq!(text["text_data"]["strikethrough"], true);
    assert_eq!(text["text_data"]["uppercase"], true);
    assert_eq!(fs::read(&input)?, original, "source document changed");

    let plain = out("plain-text.ptz");
    agent.run(Operation::AddTextLayer {
        path: input.clone(),
        layer_id: "styled".into(),
        name: "Plain".into(),
        width: 220.0,
        height: 80.0,
        x: 4.0,
        y: 6.0,
        content: "stroke and decor".into(),
        font_family: "Inter".into(),
        font_size: 32.0,
        color: "#FFFFFF".into(),
        font_weight: None,
        font_style: None,
        align: None,
        line_height: None,
        letter_spacing: None,
        box_mode: None,
        box_width: None,
        box_height: None,
        stroke_width: None,
        stroke_color: None,
        stroke_align: None,
        underline: None,
        strikethrough: None,
        uppercase: None,
        output: plain.clone(),
    })?;

    let styled_canvas = out("styled-text-canvas.ptz");
    let plain_canvas = out("plain-text-canvas.ptz");
    agent.run(Operation::ResizeCanvas {
        path: styled,
        width: 256.0,
        height: 128.0,
        output: styled_canvas.clone(),
    })?;
    agent.run(Operation::ResizeCanvas {
        path: plain,
        width: 256.0,
        height: 128.0,
        output: plain_canvas.clone(),
    })?;
    let styled_png = out("styled-text.png");
    let plain_png = out("plain-text.png");
    agent.run(Operation::Render {
        path: styled_canvas,
        output: styled_png.clone(),
    })?;
    agent.run(Operation::Render {
        path: plain_canvas,
        output: plain_png.clone(),
    })?;
    assert_ne!(
        fs::read(styled_png)?,
        fs::read(plain_png)?,
        "stroke and decorations rendered identically to plain text"
    );

    for (label, width, color, align) in [
        ("negative", Some(-1.0), None, None),
        ("color", Some(2.0), Some("nope".into()), None),
        ("align", Some(2.0), None, Some("diagonal".into())),
    ] {
        let error = agent
            .run(Operation::AddTextLayer {
                path: input.clone(),
                layer_id: "invalid".into(),
                name: "Invalid".into(),
                width: 32.0,
                height: 16.0,
                x: 0.0,
                y: 0.0,
                content: "No".into(),
                font_family: "Inter".into(),
                font_size: 10.0,
                color: "#FFFFFF".into(),
                font_weight: None,
                font_style: None,
                align: None,
                line_height: None,
                letter_spacing: None,
                box_mode: None,
                box_width: None,
                box_height: None,
                stroke_width: width,
                stroke_color: color,
                stroke_align: align,
                underline: None,
                strikethrough: None,
                uppercase: None,
                output: out("invalid-text.ptz"),
            })
            .map_err(|error| error.to_result("add_text_layer"))
            .unwrap_err();
        assert_eq!(error_code(&error), "invalid_input", "{label}");
    }
    Ok(())
}

#[test]
fn apply_crop_fill_is_not_a_noop() -> Result<(), Box<dyn Error>> {
    let workspace = Workspace::new()?;
    let input = workspace.fixture("input.ptz")?;
    let original = fs::read(&input)?;
    let agent = agent(&workspace)?;
    let output = workspace.path("filled-crop.ptz");

    let result = agent.run(Operation::ApplyCrop {
        path: input.clone(),
        x: 0.0,
        y: 0.0,
        width: 2.0,
        height: 1.0,
        rotation: None,
        target_width: None,
        target_height: None,
        delete_cropped_pixels: None,
        fill_background: Some("#FF000080".into()),
        output: output.clone(),
    })?;
    assert_eq!(result["ok"], true, "{result}");
    assert_eq!(
        result["changed"], true,
        "a background fill must change the document"
    );
    assert_eq!(result["document_version"], 1);
    assert_eq!(fs::read(&input)?, original, "source document changed");

    let document = agent.inspect(&output)?;
    let layers = document["layers"]
        .as_array()
        .ok_or("layers missing from inspect result")?;
    assert!(
        layers.iter().any(|layer| layer["is_background"] == true),
        "the fill must create or mark a background layer"
    );
    Ok(())
}

#[test]
fn apply_crop_fill_refuses_a_locked_background() -> Result<(), Box<dyn Error>> {
    // RED before fix: the fill replaced a base-locked Background's pixels
    // even though the crop loop leaves locked layers untouched. GREEN:
    // refused as invalid_input naming the lock, before any mutation.
    let workspace = Workspace::new()?;
    let input = workspace.fixture("input.ptz")?;
    let agent = agent(&workspace)?;
    let out = |name: &str| workspace.path(name);

    agent.run(Operation::SetBackgroundFlag {
        path: input.clone(),
        layer_id: "raster-1".into(),
        output: out("background.ptz"),
    })?;
    agent.run(Operation::SetLayerLocked {
        path: out("background.ptz"),
        layer_id: "raster-1".into(),
        lock: "base".into(),
        locked: true,
        output: out("locked-background.ptz"),
    })?;

    let error = agent
        .run(Operation::ApplyCrop {
            path: out("locked-background.ptz"),
            x: 0.0,
            y: 0.0,
            width: 2.0,
            height: 1.0,
            rotation: None,
            target_width: None,
            target_height: None,
            delete_cropped_pixels: None,
            fill_background: Some("#FF000080".into()),
            output: out("filled-locked.ptz"),
        })
        .map_err(|error| error.to_result("apply_crop"))
        .unwrap_err();
    assert_eq!(error_code(&error), "invalid_input", "{error}");
    assert!(error.to_string().contains("locked"), "{error}");
    Ok(())
}

#[test]
fn advanced_crop_options_round_trip() -> Result<(), Box<dyn Error>> {
    let workspace = Workspace::new()?;
    let input = workspace.fixture("input.ptz")?;
    let original = fs::read(&input)?;
    let agent = agent(&workspace)?;
    let out = |name: &str| workspace.path(name);

    let advanced = out("advanced-crop.ptz");
    let result = match agent.run(Operation::ApplyCrop {
        path: input.clone(),
        x: 0.0,
        y: 0.0,
        width: 2.0,
        height: 1.0,
        rotation: Some(30.0),
        target_width: Some(4.0),
        target_height: Some(3.0),
        delete_cropped_pixels: Some(false),
        fill_background: Some("#FF000080".into()),
        output: advanced.clone(),
    }) {
        Ok(result) => result,
        Err(error) => panic!(
            "apply_crop refused advanced options: {}",
            error.to_result("apply_crop")
        ),
    };
    assert_eq!(result["ok"], true, "{result}");
    assert_eq!(result["changed"], true);
    let document = agent.inspect(&advanced)?;
    assert_eq!(document["dimensions"]["width"], 4.0);
    assert_eq!(document["dimensions"]["height"], 3.0);
    assert_eq!(fs::read(&input)?, original, "source document changed");

    let plain = out("plain-crop.ptz");
    agent.run(Operation::ApplyCrop {
        path: input.clone(),
        x: 0.0,
        y: 0.0,
        width: 2.0,
        height: 1.0,
        rotation: None,
        target_width: None,
        target_height: None,
        delete_cropped_pixels: None,
        fill_background: None,
        output: plain.clone(),
    })?;
    let advanced_png = out("advanced-crop.png");
    let plain_png = out("plain-crop.png");
    agent.run(Operation::Render {
        path: advanced,
        output: advanced_png.clone(),
    })?;
    agent.run(Operation::Render {
        path: plain,
        output: plain_png.clone(),
    })?;
    assert_ne!(
        fs::read(advanced_png)?,
        fs::read(plain_png)?,
        "advanced crop rendered identically to plain crop"
    );

    // Red: the zero-width case supplied only target_width, so the half-pair
    // guard fired before the positive-size check it was meant to cover. Green:
    // it supplies a valid target_height and reaches positive-size validation,
    // while the half-pair guard keeps its own case.
    for (label, target_width, target_height, fill) in [
        ("target", Some(0.0), Some(1.0), None),
        ("incomplete-pair", Some(1.0), None, None),
        ("fill", None, None, Some("nope".into())),
    ] {
        let error = agent
            .run(Operation::ApplyCrop {
                path: input.clone(),
                x: 0.0,
                y: 0.0,
                width: 2.0,
                height: 1.0,
                rotation: None,
                target_width,
                target_height,
                delete_cropped_pixels: None,
                fill_background: fill,
                output: out("invalid-crop.ptz"),
            })
            .map_err(|error| error.to_result("apply_crop"))
            .unwrap_err();
        assert_eq!(error_code(&error), "invalid_input", "{label}");
    }
    Ok(())
}

#[test]
fn paint_gradient_round_trip() -> Result<(), Box<dyn Error>> {
    let workspace = Workspace::new()?;
    let input = workspace.fixture("input.ptz")?;
    let original = fs::read(&input)?;
    let agent = agent(&workspace)?;
    let out = |name: &str| workspace.path(name);
    let gradient = json!({
        "kind": "linear",
        "start": [0.0, 0.0],
        "end": [128.0, 0.0],
        "radius": 0.0,
        "stops": [
            {"position": 0.0, "color": "#000000"},
            {"position": 1.0, "color": "#FFFFFF"},
        ],
    });

    let painted = out("painted.ptz");
    let result = match agent.run(Operation::PaintGradient {
        path: input.clone(),
        layer_id: "gradient".into(),
        name: "Gradient".into(),
        x: 4.0,
        y: 6.0,
        width: 128.0,
        height: 64.0,
        gradient: gradient.clone(),
        output: painted.clone(),
    }) {
        Ok(result) => result,
        Err(error) => panic!(
            "paint_gradient refused: {}",
            error.to_result("paint_gradient")
        ),
    };
    assert_eq!(result["ok"], true, "{result}");
    assert_eq!(result["changed"], true);
    assert_eq!(result["document_version"], 1);
    let document = agent.inspect(&painted)?;
    let layer = layer(&document, "gradient")?;
    assert_eq!(layer["layer_type"], "raster");
    assert_eq!(layer["width"], 128.0);
    assert_eq!(layer["height"], 64.0);
    assert_eq!(fs::read(&input)?, original, "source document changed");

    let reversed = json!({
        "kind": "linear",
        "start": [0.0, 0.0],
        "end": [128.0, 0.0],
        "radius": 0.0,
        "stops": [
            {"position": 0.0, "color": "#FFFFFF"},
            {"position": 1.0, "color": "#000000"},
        ],
    });
    let other = out("reversed.ptz");
    agent.run(Operation::PaintGradient {
        path: input.clone(),
        layer_id: "gradient".into(),
        name: "Reversed".into(),
        x: 4.0,
        y: 6.0,
        width: 128.0,
        height: 64.0,
        gradient: reversed,
        output: other.clone(),
    })?;

    let painted_canvas = out("painted-canvas.ptz");
    let other_canvas = out("reversed-canvas.ptz");
    agent.run(Operation::ResizeCanvas {
        path: painted,
        width: 256.0,
        height: 128.0,
        output: painted_canvas.clone(),
    })?;
    agent.run(Operation::ResizeCanvas {
        path: other,
        width: 256.0,
        height: 128.0,
        output: other_canvas.clone(),
    })?;
    let painted_png = out("painted.png");
    let other_png = out("reversed.png");
    agent.run(Operation::Render {
        path: painted_canvas,
        output: painted_png.clone(),
    })?;
    agent.run(Operation::Render {
        path: other_canvas,
        output: other_png.clone(),
    })?;
    assert_ne!(
        fs::read(painted_png)?,
        fs::read(other_png)?,
        "reversed gradient rendered identically"
    );

    for (label, bad) in [
        ("empty", json!({"kind":"linear","stops":[]})),
        (
            "range",
            json!({
                "kind":"linear",
                "start":[0.0,0.0],
                "end":[8.0,8.0],
                "radius":0.0,
                "stops":[{"position":0.0,"color":"#000000"},{"position":2.0,"color":"#FFFFFF"}]
            }),
        ),
    ] {
        let error = agent
            .run(Operation::PaintGradient {
                path: input.clone(),
                layer_id: "invalid".into(),
                name: "Invalid".into(),
                x: 0.0,
                y: 0.0,
                width: 8.0,
                height: 8.0,
                gradient: bad,
                output: out("invalid-gradient.ptz"),
            })
            .map_err(|error| error.to_result("paint_gradient"))
            .unwrap_err();
        assert_eq!(error_code(&error), "invalid_input", "{label}");
    }
    Ok(())
}

#[test]
fn shape_gradient_fill_round_trip() -> Result<(), Box<dyn Error>> {
    let workspace = Workspace::new()?;
    let input = workspace.fixture("input.ptz")?;
    let original = fs::read(&input)?;
    let agent = agent(&workspace)?;
    let linear = json!({
        "kind": "linear",
        "start": [0.0, 0.0],
        "end": [128.0, 72.0],
        "radius": 0.0,
        "stops": [
            {"position": 0.0, "color": "#FF0000"},
            {"position": 1.0, "color": "#0000FF"},
        ],
    });

    let gradient_doc = workspace.path("gradient.ptz");
    let result = match agent.run(Operation::AddShapeLayer {
        path: input.clone(),
        layer_id: "gradient".into(),
        name: "Gradient".into(),
        width: 128.0,
        height: 72.0,
        x: 4.0,
        y: 6.0,
        kind: "rect".into(),
        radius: None,
        fill_color: None,
        fill_gradient: Some(linear.clone()),
        stroke_color: None,
        stroke_width: None,
        stroke_enabled: None,
        arrow_head: None,
        output: gradient_doc.clone(),
    }) {
        Ok(result) => result,
        Err(error) => panic!(
            "add_shape_layer refused gradient: {}",
            error.to_result("add_shape_layer")
        ),
    };
    assert_eq!(result["ok"], true, "{result}");
    assert_eq!(result["changed"], true);
    assert_eq!(result["document_version"], 1);
    let document = agent.inspect(&gradient_doc)?;
    let shape = layer(&document, "gradient")?;
    assert_eq!(shape["shape_params"]["fill"]["kind"], "gradient");
    assert_eq!(shape["shape_params"]["fill"]["gradient"]["kind"], "linear");
    assert_eq!(
        shape["shape_params"]["fill"]["gradient"]["stops"][1]["color"],
        "#0000FF"
    );
    assert_eq!(fs::read(&input)?, original, "source document changed");

    let radial = json!({
        "kind": "radial",
        "start": [64.0, 36.0],
        "end": [64.0, 36.0],
        "radius": 64.0,
        "stops": [
            {"position": 0.0, "color": "#FFFFFF"},
            {"position": 1.0, "color": "#000000"},
        ],
    });
    let radial_doc = workspace.path("radial.ptz");
    assert_eq!(
        agent.run(Operation::AddShapeLayer {
            path: input.clone(),
            layer_id: "radial".into(),
            name: "Radial".into(),
            width: 128.0,
            height: 72.0,
            x: 4.0,
            y: 6.0,
            kind: "ellipse".into(),
            radius: None,
            fill_color: None,
            fill_gradient: Some(radial),
            stroke_color: None,
            stroke_width: None,
            stroke_enabled: None,
            arrow_head: None,
            output: radial_doc.clone(),
        })?["ok"],
        true
    );
    let radial_document = agent.inspect(&radial_doc)?;
    let radial_shape = layer(&radial_document, "radial")?;
    assert_eq!(
        radial_shape["shape_params"]["fill"]["gradient"]["kind"],
        "radial"
    );

    let solid_doc = workspace.path("solid.ptz");
    agent.run(Operation::AddShapeLayer {
        path: input.clone(),
        layer_id: "gradient".into(),
        name: "Solid".into(),
        width: 128.0,
        height: 72.0,
        x: 4.0,
        y: 6.0,
        kind: "rect".into(),
        radius: None,
        fill_color: Some("#FF0000".into()),
        fill_gradient: None,
        stroke_color: None,
        stroke_width: None,
        stroke_enabled: None,
        arrow_head: None,
        output: solid_doc.clone(),
    })?;

    let output = |name: &str| workspace.path(name);
    let gradient_canvas = output("gradient-canvas.ptz");
    let solid_canvas = output("solid-canvas.ptz");
    agent.run(Operation::ResizeCanvas {
        path: gradient_doc,
        width: 256.0,
        height: 144.0,
        output: gradient_canvas.clone(),
    })?;
    agent.run(Operation::ResizeCanvas {
        path: solid_doc,
        width: 256.0,
        height: 144.0,
        output: solid_canvas.clone(),
    })?;
    let gradient_png = output("gradient.png");
    let solid_png = output("solid.png");
    assert_eq!(
        agent.run(Operation::Render {
            path: gradient_canvas,
            output: gradient_png.clone(),
        })?["ok"],
        true
    );
    assert_eq!(
        agent.run(Operation::Render {
            path: solid_canvas,
            output: solid_png.clone(),
        })?["ok"],
        true
    );
    assert_ne!(
        fs::read(gradient_png)?,
        fs::read(solid_png)?,
        "gradient rendered identically to a solid fill"
    );

    let conflict = agent
        .run(Operation::AddShapeLayer {
            path: input.clone(),
            layer_id: "conflict".into(),
            name: "Conflict".into(),
            width: 8.0,
            height: 8.0,
            x: 0.0,
            y: 0.0,
            kind: "rect".into(),
            radius: None,
            fill_color: Some("#FF0000".into()),
            fill_gradient: Some(linear.clone()),
            stroke_color: None,
            stroke_width: None,
            stroke_enabled: None,
            arrow_head: None,
            output: output("conflict.ptz"),
        })
        .map_err(|error| error.to_result("add_shape_layer"))
        .unwrap_err();
    assert_eq!(error_code(&conflict), "invalid_input");

    let malformed = agent
        .run(Operation::AddShapeLayer {
            path: input,
            layer_id: "malformed".into(),
            name: "Malformed".into(),
            width: 8.0,
            height: 8.0,
            x: 0.0,
            y: 0.0,
            kind: "rect".into(),
            radius: None,
            fill_color: None,
            fill_gradient: Some(json!({"kind": "linear", "stops": "no"})),
            stroke_color: None,
            stroke_width: None,
            stroke_enabled: None,
            arrow_head: None,
            output: output("malformed.ptz"),
        })
        .map_err(|error| error.to_result("add_shape_layer"))
        .unwrap_err();
    assert_eq!(error_code(&malformed), "invalid_input");
    Ok(())
}

#[test]
fn optional_text_and_shape_fields_round_trip() -> Result<(), Box<dyn Error>> {
    let workspace = Workspace::new()?;
    let input = workspace.fixture("input.ptz")?;
    let agent = agent(&workspace)?;
    let out = |name: &str| workspace.path(name);

    let text = out("typed-text.ptz");
    agent.run(Operation::AddTextLayer {
        stroke_width: None,
        stroke_color: None,
        stroke_align: None,
        underline: None,
        strikethrough: None,
        uppercase: None,
        path: input.clone(),
        layer_id: "typed".into(),
        name: "Typed".into(),
        width: 32.0,
        height: 16.0,
        x: 0.0,
        y: 0.0,
        content: "Typed".into(),
        font_family: "Inter".into(),
        font_size: 10.0,
        color: "#FFFFFF".into(),
        font_weight: None,
        font_style: None,
        align: Some("center".into()),
        line_height: Some(1.5),
        letter_spacing: Some(2.0),
        box_mode: Some("point".into()),
        box_width: None,
        box_height: None,
        output: text.clone(),
    })?;
    let doc = agent.inspect(&text)?;
    let typed_layer = layer(&doc, "typed")?;
    assert_eq!(typed_layer["text_data"]["fontWeight"], 400.0);
    assert_eq!(typed_layer["text_data"]["align"], "center");
    assert_eq!(typed_layer["text_data"]["lineHeight"], 1.5);
    assert_eq!(typed_layer["text_data"]["letterSpacing"], 2.0);
    assert_eq!(typed_layer["text_data"]["boxMode"], "point");

    let shape = out("stroked-shape.ptz");
    agent.run(Operation::AddShapeLayer {
        fill_gradient: None,
        path: text,
        layer_id: "stroked".into(),
        name: "Stroked".into(),
        width: 16.0,
        height: 16.0,
        x: 0.0,
        y: 0.0,
        kind: "star".into(),
        radius: Some(3.0),
        fill_color: Some("#FF0000".into()),
        stroke_color: Some("#00FF00".into()),
        stroke_width: Some(1.5),
        stroke_enabled: Some(true),
        arrow_head: Some(false),
        output: shape.clone(),
    })?;
    let doc = agent.inspect(&shape)?;
    let stroked_layer = layer(&doc, "stroked")?;
    assert_eq!(stroked_layer["shape_params"]["kind"], "star");
    assert_eq!(stroked_layer["shape_params"]["radius"], 3.0);
    assert_eq!(stroked_layer["shape_params"]["stroke"]["color"], "#00FF00");
    assert_eq!(stroked_layer["shape_params"]["stroke"]["width"], 1.5);
    assert_eq!(stroked_layer["shape_params"]["stroke"]["enabled"], true);

    let area_without_box = agent
        .run(Operation::AddTextLayer {
            stroke_width: None,
            stroke_color: None,
            stroke_align: None,
            underline: None,
            strikethrough: None,
            uppercase: None,
            path: input,
            layer_id: "unsupported".into(),
            name: "Unsupported".into(),
            width: 32.0,
            height: 16.0,
            x: 0.0,
            y: 0.0,
            content: "No".into(),
            font_family: "Inter".into(),
            font_size: 10.0,
            color: "#FFFFFF".into(),
            font_weight: None,
            font_style: None,
            align: None,
            line_height: None,
            letter_spacing: None,
            box_mode: Some("area".into()),
            box_width: None,
            box_height: None,
            output: out("unsupported-text.ptz"),
        })
        .map_err(|error| error.to_result("add_text_layer"))
        .unwrap_err();
    assert_eq!(error_code(&area_without_box), "invalid_input");
    Ok(())
}

#[test]
fn mcp_thumbnail_pipeline_starts_from_an_empty_document() -> Result<(), Box<dyn Error>> {
    let workspace = Workspace::new()?;
    let binary = env!("CARGO_BIN_EXE_photrez-agent");
    let root = workspace.root_arg();
    let mut child = ReapChild(
        Command::new(binary)
            .args(["mcp", "--read-root", &root, "--write-root", &root])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?,
    );
    let mut stdin = child.stdin.take().ok_or("MCP stdin missing")?;
    writeln!(
        stdin,
        "{}",
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2026-07-28","capabilities":{},"clientInfo":{"name":"thumbnail-test","version":"0"}}})
    )?;
    writeln!(
        stdin,
        "{}",
        json!({"jsonrpc":"2.0","method":"notifications/initialized"})
    )?;

    let source_doc = workspace.path("source.ptz");
    let output_doc = workspace.path("thumbnail.ptz");
    let blank_doc = workspace.path("blank.ptz");
    let title_png = workspace.path("title.png");
    let final_png = workspace.path("thumbnail.png");
    let calls = [
        json!({"name":"create_document","arguments":{"document_id":"agent-doc","name":"Agent Document","width":640.0,"height":360.0,"output_path":source_doc.to_string_lossy()}}),
        json!({"name":"create_document","arguments":{"document_id":"blank-doc","name":"Blank Document","width":1280.0,"height":720.0,"output_path":blank_doc.to_string_lossy()}}),
        json!({"name":"inspect_document","arguments":{"path":source_doc.to_string_lossy()}}),
        json!({"name":"resize_canvas","arguments":{"path":source_doc.to_string_lossy(),"width":1280.0,"height":720.0,"output_path":output_doc.to_string_lossy()}}),
        json!({"name":"add_text_layer","arguments":{"path":output_doc.to_string_lossy(),"layer_id":"title","name":"Title","width":1280.0,"height":200.0,"x":40.0,"y":80.0,"content":"YouTube Thumbnail","font_family":"Inter","font_size":96.0,"color":"#FFFFFF","output_path":workspace.path("with-title.ptz").to_string_lossy()}}),
        json!({"name":"add_shape_layer","arguments":{"path":workspace.path("with-title.ptz").to_string_lossy(),"layer_id":"badge","name":"Badge","width":300.0,"height":300.0,"x":900.0,"y":300.0,"kind":"star","fill_color":"#FF0000","output_path":workspace.path("with-shape.ptz").to_string_lossy()}}),
        json!({"name":"render_document","arguments":{"path":workspace.path("with-shape.ptz").to_string_lossy(),"output_path":title_png.to_string_lossy()}}),
        json!({"name":"render_document","arguments":{"path":blank_doc.to_string_lossy(),"output_path":final_png.to_string_lossy()}}),
    ];
    let stdout = child.stdout.take().ok_or("MCP stdout missing")?;
    let lines = spawn_response_reader(stdout);
    // Send each call only after its prerequisite reply arrives. rmcp handles
    // requests on separate tasks, so pipelining dependent calls lets a later
    // call read an input file the earlier call has not written yet.
    let mut responses = Vec::with_capacity(calls.len());
    for (index, call) in calls.iter().enumerate() {
        let id = (index + 2) as u64;
        writeln!(
            stdin,
            "{}",
            json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":call})
        )?;
        responses.push(await_reply(&lines, &mut child, id, MCP_RESPONSE_TIMEOUT)?);
    }
    child.stdin = Some(stdin);
    assert_eq!(responses.len(), calls.len());
    for response in &responses {
        assert_eq!(response["result"]["isError"], false, "{response}");
    }

    let inspected = tool_result(&responses[2])?;
    assert_eq!(inspected["document_id"], "agent-doc");
    assert_eq!(inspected["dimensions"]["width"], 640.0);
    assert_eq!(inspected["layers"].as_array().map(Vec::len), Some(0));

    let title_bytes = fs::read(&title_png)?;
    let blank_bytes = fs::read(&final_png)?;
    assert_ne!(title_bytes, blank_bytes);
    assert!(title_bytes.len() > 100);
    assert_eq!(&title_bytes[..8], b"\x89PNG\r\n\x1a\n");
    let width = u32::from_be_bytes(
        title_bytes[16..20]
            .try_into()
            .map_err(|_| "PNG width bytes missing")?,
    );
    let height = u32::from_be_bytes(
        title_bytes[20..24]
            .try_into()
            .map_err(|_| "PNG height bytes missing")?,
    );
    assert_eq!(width, 1280);
    assert_eq!(height, 720);

    let file = fs::File::open(&output_doc)?;
    let mut archive = zip::ZipArchive::new(file)?;
    let mut entry = archive.by_name("document.json")?;
    let mut document_text = String::new();
    entry.read_to_string(&mut document_text)?;
    let document: Value = serde_json::from_str(&document_text)?;
    assert_eq!(document["id"], "agent-doc");
    assert_eq!(document["name"], "Agent Document");
    assert_eq!(document["width"], 1280.0);
    assert_eq!(document["height"], 720.0);
    Ok(())
}

#[test]
fn add_image_layer_round_trip() -> Result<(), Box<dyn Error>> {
    let workspace = Workspace::new()?;
    let doc = workspace.fixture("input.ptz")?;
    let image = workspace.path("source.png");
    let width = 4u32;
    let height = 2u32;
    let rgba = vec![255u8; (width * height * 4) as usize];
    let png = photrez_core::pixel::export::encode_image(width, height, &rgba, "png", 100)
        .map_err(|error| format!("encode test image: {error}"))?;
    fs::write(&image, png)?;
    let original = fs::read(&doc)?;
    let agent = agent(&workspace)?;
    let out = |name: &str| workspace.path(name);

    let result = agent.run(Operation::AddImageLayer {
        path: doc.clone(),
        image: image.clone(),
        layer_id: "photo".into(),
        name: "Photo".into(),
        x: 0.0,
        y: 0.0,
        output: out("with-photo.ptz"),
    })?;
    assert_eq!(result["ok"], true, "{result}");
    assert_eq!(result["changed"], true);
    assert_eq!(result["document_version"], 1);
    let updated = agent.inspect(&out("with-photo.ptz"))?;
    let photo = layer(&updated, "photo")?;
    assert_eq!(photo["layer_type"], "raster");
    assert_eq!(photo["width"], 4.0);
    assert_eq!(photo["height"], 2.0);

    let rendered = agent.run(Operation::Render {
        path: out("with-photo.ptz"),
        output: out("with-photo.png"),
    })?;
    assert_eq!(rendered["ok"], true);
    let base = agent.run(Operation::Render {
        path: doc.clone(),
        output: out("base.png"),
    })?;
    assert_eq!(base["ok"], true);
    assert_ne!(fs::read(out("with-photo.png"))?, fs::read(out("base.png"))?);

    let duplicate = agent
        .run(Operation::AddImageLayer {
            path: doc.clone(),
            image: image.clone(),
            layer_id: "raster-1".into(),
            name: "Duplicate".into(),
            x: 0.0,
            y: 0.0,
            output: out("duplicate-id.ptz"),
        })
        .map_err(|error| error.to_result("add_image_layer"))
        .unwrap_err();
    assert_eq!(error_code(&duplicate), "invalid_input");

    let outside = temp_root().join("photrez-agent-outside-image.ptz");
    let result = agent
        .run(Operation::AddImageLayer {
            path: doc.clone(),
            image: outside,
            layer_id: "outside".into(),
            name: "Outside".into(),
            x: 0.0,
            y: 0.0,
            output: out("outside-image.ptz"),
        })
        .map_err(|error| error.to_result("add_image_layer"))
        .unwrap_err();
    assert_eq!(error_code(&result), "path_outside_root");

    let taken = out("taken-image.ptz");
    fs::write(&taken, b"caller owned")?;
    let result = agent
        .run(Operation::AddImageLayer {
            path: doc.clone(),
            image: image.clone(),
            layer_id: "taken".into(),
            name: "Taken".into(),
            x: 0.0,
            y: 0.0,
            output: taken,
        })
        .map_err(|error| error.to_result("add_image_layer"))
        .unwrap_err();
    assert_eq!(error_code(&result), "output_exists");
    assert_eq!(fs::read(&doc)?, original);
    Ok(())
}

#[test]
fn create_document_refuses_invalid_dimensions_existing_output_and_outside_root()
-> Result<(), Box<dyn Error>> {
    let workspace = Workspace::new()?;
    let agent = agent(&workspace)?;
    let out = |name: &str| workspace.path(name);

    let invalid = agent
        .run(Operation::CreateDocument {
            document_id: "bad".into(),
            name: "Bad".into(),
            width: 0.0,
            height: 720.0,
            output: out("invalid.ptz"),
        })
        .map_err(|error| error.to_result("create_document"))
        .unwrap_err();
    assert_eq!(error_code(&invalid), "invalid_input");

    let missing_name = agent
        .run(Operation::CreateDocument {
            document_id: "".into(),
            name: "No id".into(),
            width: 640.0,
            height: 360.0,
            output: out("no-id.ptz"),
        })
        .map_err(|error| error.to_result("create_document"))
        .unwrap_err();
    assert_eq!(error_code(&missing_name), "invalid_input");

    let taken = out("taken.ptz");
    fs::write(&taken, b"caller owned")?;
    let result = agent
        .run(Operation::CreateDocument {
            document_id: "taken".into(),
            name: "Taken".into(),
            width: 640.0,
            height: 360.0,
            output: taken,
        })
        .map_err(|error| error.to_result("create_document"))
        .unwrap_err();
    assert_eq!(error_code(&result), "output_exists");

    let outside = temp_root().join("photrez-agent-outside-create.ptz");
    let result = agent
        .run(Operation::CreateDocument {
            document_id: "outside".into(),
            name: "Outside".into(),
            width: 640.0,
            height: 360.0,
            output: outside,
        })
        .map_err(|error| error.to_result("create_document"))
        .unwrap_err();
    assert_eq!(error_code(&result), "path_outside_root");
    Ok(())
}

fn tool_result(call: &Value) -> Result<Value, Box<dyn Error>> {
    let text = call["result"]["content"][0]["text"]
        .as_str()
        .ok_or("tool response text missing")?;
    Ok(serde_json::from_str(text)?)
}

#[test]
fn add_and_delete_layer_round_trip() -> Result<(), Box<dyn Error>> {
    let workspace = Workspace::new()?;
    let input = workspace.fixture("input.ptz")?;
    let agent = agent(&workspace)?;
    let out = |name: &str| workspace.path(name);

    agent.run(Operation::AddLayer {
        path: input.clone(),
        layer_id: "extra".into(),
        name: "Extra".into(),
        width: 2.0,
        height: 1.0,
        output: out("with-extra.ptz"),
    })?;
    let added = agent.inspect(&out("with-extra.ptz"))?;
    assert_eq!(added["layers"].as_array().map(Vec::len), Some(2));
    assert_eq!(layer(&added, "extra")?["name"], "Extra");

    agent.run(Operation::DeleteLayer {
        path: out("with-extra.ptz"),
        layer_id: "extra".into(),
        output: out("without-extra.ptz"),
    })?;
    let deleted = agent.inspect(&out("without-extra.ptz"))?;
    assert_eq!(deleted["layers"].as_array().map(Vec::len), Some(1));
    assert!(layer(&deleted, "extra").is_err());

    let rendered = agent.run(Operation::Render {
        path: out("with-extra.ptz"),
        output: out("with-extra.png"),
    })?;
    assert_eq!(rendered["ok"], true);
    Ok(())
}

#[test]
fn batch_structural_operations_round_trip() -> Result<(), Box<dyn Error>> {
    let workspace = Workspace::new()?;
    let input = workspace.fixture("input.ptz")?;
    let original = fs::read(&input)?;
    let agent = agent(&workspace)?;
    let out = |name: &str| workspace.path(name);

    let with_a = out("with-a.ptz");
    agent.run(Operation::AddLayer {
        path: input.clone(),
        layer_id: "a".into(),
        name: "A".into(),
        width: 2.0,
        height: 1.0,
        output: with_a.clone(),
    })?;
    let three = out("three.ptz");
    agent.run(Operation::AddLayer {
        path: with_a,
        layer_id: "b".into(),
        name: "B".into(),
        width: 2.0,
        height: 1.0,
        output: three.clone(),
    })?;
    let before = agent.inspect(&three)?["document_version"]
        .as_u64()
        .ok_or("version missing")?;

    let duplicated = out("duplicated.ptz");
    let result = agent.run(Operation::DuplicateLayers {
        path: three.clone(),
        layer_ids: vec!["raster-1".into(), "a".into()],
        new_layer_ids: vec!["raster-copy".into(), "a-copy".into()],
        output: duplicated.clone(),
    })?;
    assert_eq!(result["ok"], true);
    assert_eq!(result["changed"], true);
    assert_eq!(result["document_version"], before + 1);
    let dup_doc = agent.inspect(&duplicated)?;
    assert_eq!(dup_doc["layers"].as_array().map(Vec::len), Some(5));
    layer(&dup_doc, "raster-copy")?;
    layer(&dup_doc, "a-copy")?;

    let deleted = out("deleted.ptz");
    let result = agent.run(Operation::DeleteLayers {
        path: duplicated,
        layer_ids: vec!["a".into(), "a-copy".into()],
        output: deleted.clone(),
    })?;
    assert_eq!(result["ok"], true);
    assert_eq!(result["document_version"], before + 1);
    let del_doc = agent.inspect(&deleted)?;
    assert_eq!(del_doc["layers"].as_array().map(Vec::len), Some(3));
    assert!(layer(&del_doc, "a").is_err());
    assert!(layer(&del_doc, "a-copy").is_err());

    let repeated = agent
        .run(Operation::DeleteLayers {
            path: deleted,
            layer_ids: vec!["a".into()],
            output: out("repeated.ptz"),
        })
        .map_err(|error| error.to_result("delete_layers"))
        .unwrap_err();
    assert_eq!(error_code(&repeated), "unknown_layer");

    let unknown = agent
        .run(Operation::DuplicateLayers {
            path: three.clone(),
            layer_ids: vec!["raster-1".into(), "missing".into()],
            new_layer_ids: vec!["x".into(), "y".into()],
            output: out("unknown.ptz"),
        })
        .map_err(|error| error.to_result("duplicate_layers"))
        .unwrap_err();
    assert_eq!(error_code(&unknown), "unknown_layer");

    let mismatch = agent
        .run(Operation::DuplicateLayers {
            path: three.clone(),
            layer_ids: vec!["raster-1".into()],
            new_layer_ids: vec!["x".into(), "y".into()],
            output: out("mismatch.ptz"),
        })
        .map_err(|error| error.to_result("duplicate_layers"))
        .unwrap_err();
    assert_eq!(error_code(&mismatch), "invalid_input");

    let taken = agent
        .run(Operation::DuplicateLayers {
            path: three.clone(),
            layer_ids: vec!["raster-1".into()],
            new_layer_ids: vec!["raster-1".into()],
            output: out("taken-id.ptz"),
        })
        .map_err(|error| error.to_result("duplicate_layers"))
        .unwrap_err();
    assert_eq!(error_code(&taken), "invalid_input");

    let outside = temp_root().join("photrez-agent-outside-batch.ptz");
    let result = agent
        .run(Operation::DeleteLayers {
            path: outside,
            layer_ids: vec!["raster-1".into()],
            output: out("outside-batch.ptz"),
        })
        .map_err(|error| error.to_result("delete_layers"))
        .unwrap_err();
    assert_eq!(error_code(&result), "path_outside_root");

    let taken_output = out("output-exists.ptz");
    fs::write(&taken_output, b"caller owned")?;
    let result = agent
        .run(Operation::DeleteLayers {
            path: three,
            layer_ids: vec!["b".into()],
            output: taken_output,
        })
        .map_err(|error| error.to_result("delete_layers"))
        .unwrap_err();
    assert_eq!(error_code(&result), "output_exists");
    assert_eq!(fs::read(&input)?, original);
    Ok(())
}

#[test]
fn batch_structural_commands_are_reachable_from_cli() -> Result<(), Box<dyn Error>> {
    let workspace = Workspace::new()?;
    let input = workspace.fixture("input.ptz")?;
    let agent = agent(&workspace)?;
    let out = |name: &str| workspace.path(name);
    let with_a = out("cli-with-a.ptz");
    agent.run(Operation::AddLayer {
        path: input,
        layer_id: "a".into(),
        name: "A".into(),
        width: 2.0,
        height: 1.0,
        output: with_a.clone(),
    })?;
    let root = workspace.root_arg();
    let binary = env!("CARGO_BIN_EXE_photrez-agent");
    let source = with_a.to_string_lossy().into_owned();

    let duplicated = out("cli-duplicated.ptz");
    let duplicated_arg = duplicated.to_string_lossy().into_owned();
    let output = Command::new(binary)
        .args([
            "duplicate-layers",
            "--read-root",
            &root,
            "--write-root",
            &root,
            "--layer",
            "raster-1",
            "--layer",
            "a",
            "--new-layer-id",
            "copy-a",
            "--new-layer-id",
            "copy-b",
            "--json",
            &source,
            &duplicated_arg,
        ])
        .output()?;
    assert!(output.status.success());
    let result: Value = serde_json::from_slice(&output.stdout)?;
    assert_eq!(result["ok"], true);
    let doc = agent.inspect(&duplicated)?;
    assert_eq!(doc["layers"].as_array().map(Vec::len), Some(4));
    layer(&doc, "copy-a")?;
    layer(&doc, "copy-b")?;

    let deleted = out("cli-deleted.ptz");
    let deleted_arg = deleted.to_string_lossy().into_owned();
    let output = Command::new(binary)
        .args([
            "delete-layers",
            "--read-root",
            &root,
            "--write-root",
            &root,
            "--layer",
            "a",
            "--layer",
            "copy-b",
            "--json",
            &duplicated_arg,
            &deleted_arg,
        ])
        .output()?;
    assert!(output.status.success());
    let result: Value = serde_json::from_slice(&output.stdout)?;
    assert_eq!(result["ok"], true);
    let doc = agent.inspect(&deleted)?;
    assert_eq!(doc["layers"].as_array().map(Vec::len), Some(2));
    Ok(())
}

#[test]
fn invert_selection_round_trip() -> Result<(), Box<dyn Error>> {
    let workspace = Workspace::new()?;
    let input = workspace.fixture("input.ptz")?;
    let original = fs::read(&input)?;
    let agent = agent(&workspace)?;
    let out = |name: &str| workspace.path(name);

    let empty = out("no-selection.ptz");
    agent.run(Operation::ClearSelection {
        path: input.clone(),
        output: empty.clone(),
    })?;
    assert!(agent.inspect(&empty)?["selection"].is_null());

    let inverted = out("inverted.ptz");
    let result = agent.run(Operation::InvertSelection {
        path: empty,
        output: inverted.clone(),
    })?;
    assert_eq!(result["ok"], true);
    assert_eq!(result["changed"], true);
    assert_eq!(result["document_version"], 1);
    let doc = agent.inspect(&inverted)?;
    assert_eq!(doc["selection"]["x"], 0.0);
    assert_eq!(doc["selection"]["y"], 0.0);
    assert_eq!(
        doc["selection"]["width"].as_f64(),
        doc["dimensions"]["width"]
            .as_u64()
            .map(|value| value as f64)
    );
    assert_eq!(
        doc["selection"]["height"].as_f64(),
        doc["dimensions"]["height"]
            .as_u64()
            .map(|value| value as f64)
    );

    let again = out("inverted-again.ptz");
    let result = agent.run(Operation::InvertSelection {
        path: inverted,
        output: again.clone(),
    })?;
    assert_eq!(result["ok"], true);
    assert!(
        result["document_version"]
            .as_u64()
            .is_some_and(|version| version > 0)
    );
    let doc = agent.inspect(&again)?;
    assert_eq!(doc["selection"]["inverted"], true);

    // A rectangular selection inverted twice stores `inverted: Some(false)`.
    // Setting the same geometry again must report no change; comparing the raw
    // flag treated the absent/`false` pair as an edit.
    let rect = out("rect.ptz");
    agent.run(Operation::SetSelection {
        path: input.clone(),
        x: 0.0,
        y: 0.0,
        width: 1.0,
        height: 1.0,
        angle: 0.0,
        output: rect.clone(),
    })?;
    let flipped = out("rect-inverted.ptz");
    agent.run(Operation::InvertSelection {
        path: rect,
        output: flipped.clone(),
    })?;
    let restored = out("rect-restored.ptz");
    agent.run(Operation::InvertSelection {
        path: flipped,
        output: restored.clone(),
    })?;
    assert_eq!(agent.inspect(&restored)?["selection"]["inverted"], false);
    let repeat = agent.run(Operation::SetSelection {
        path: restored,
        x: 0.0,
        y: 0.0,
        width: 1.0,
        height: 1.0,
        angle: 0.0,
        output: out("rect-repeat.ptz"),
    })?;
    assert_eq!(repeat["changed"], false);

    let outside = temp_root().join("photrez-agent-outside-invert.ptz");
    let result = agent
        .run(Operation::InvertSelection {
            path: outside,
            output: out("outside-invert.ptz"),
        })
        .map_err(|error| error.to_result("invert_selection"))
        .unwrap_err();
    assert_eq!(error_code(&result), "path_outside_root");

    let taken = out("invert-output-exists.ptz");
    fs::write(&taken, b"caller owned")?;
    let result = agent
        .run(Operation::InvertSelection {
            path: input.clone(),
            output: taken,
        })
        .map_err(|error| error.to_result("invert_selection"))
        .unwrap_err();
    assert_eq!(error_code(&result), "output_exists");
    assert_eq!(fs::read(&input)?, original);
    Ok(())
}

#[test]
fn transform_and_adjustment_operations_round_trip() -> Result<(), Box<dyn Error>> {
    let workspace = Workspace::new()?;
    let input = workspace.fixture("input.ptz")?;
    let agent = agent(&workspace)?;
    let out = |name: &str| workspace.path(name);

    agent.run(Operation::TransformLayer {
        path: input.clone(),
        layer_id: "raster-1".into(),
        x: 3.0,
        y: 4.0,
        scale_x: 1.5,
        scale_y: 0.5,
        rotation: 0.25,
        flip_h: true,
        flip_v: false,
        output: out("transform.ptz"),
    })?;
    let before = agent.inspect(&out("transform.ptz"))?;
    let prior_flag = layer(&before, "raster-1")?["has_adjustments"].clone();
    let adjusted = agent.run(Operation::SetLayerAdjustment {
        path: out("transform.ptz"),
        layer_id: "raster-1".into(),
        brightness: 0.1,
        contrast: 0.2,
        saturation: 0.3,
        output: out("adjust.ptz"),
    })?;
    assert_eq!(
        adjusted["changes"].as_array().map(Vec::len),
        Some(2),
        "{adjusted}"
    );
    assert_eq!(adjusted["changes"][1]["field"], "has_adjustments");
    assert_eq!(adjusted["changes"][1]["from"], prior_flag);
    assert_eq!(adjusted["changes"][1]["to"], true);
    let document = agent.inspect(&out("adjust.ptz"))?;
    assert_eq!(layer(&document, "raster-1")?["transform"]["x"], 3.0);
    assert_eq!(
        layer(&document, "raster-1")?["basic_adjustment"]["brightness"],
        0.1
    );

    let cleared = agent.run(Operation::ClearLayerAdjustment {
        path: out("adjust.ptz"),
        layer_id: "raster-1".into(),
        output: out("clear-adjust.ptz"),
    })?;
    assert_eq!(
        cleared["changes"].as_array().map(Vec::len),
        Some(2),
        "{cleared}"
    );
    assert_eq!(cleared["changes"][1]["field"], "has_adjustments");
    assert_eq!(cleared["changes"][1]["from"], true);
    assert_eq!(cleared["changes"][1]["to"], false);
    let cleared = agent.inspect(&out("clear-adjust.ptz"))?;
    assert!(layer(&cleared, "raster-1")?["basic_adjustment"].is_null());
    Ok(())
}

#[test]
fn canvas_and_selection_operations_round_trip() -> Result<(), Box<dyn Error>> {
    let workspace = Workspace::new()?;
    let input = workspace.fixture("input.ptz")?;
    let agent = agent(&workspace)?;
    let out = |name: &str| workspace.path(name);

    agent.run(Operation::ResizeCanvas {
        path: input.clone(),
        width: 4.0,
        height: 2.0,
        output: out("resize.ptz"),
    })?;
    let resized = agent.inspect(&out("resize.ptz"))?;
    assert_eq!(resized["dimensions"]["width"], 4);
    assert_eq!(resized["dimensions"]["height"], 2);

    agent.run(Operation::CropCanvas {
        path: out("resize.ptz"),
        x: 0.0,
        y: 0.0,
        width: 2.0,
        height: 1.0,
        output: out("crop.ptz"),
    })?;
    let cropped = agent.inspect(&out("crop.ptz"))?;
    assert_eq!(cropped["dimensions"]["width"], 2);

    agent.run(Operation::SelectAll {
        path: out("crop.ptz"),
        output: out("select-all.ptz"),
    })?;
    let selected = agent.inspect(&out("select-all.ptz"))?;
    assert_eq!(selected["selection"]["width"], 2.0);

    agent.run(Operation::SetSelection {
        path: out("select-all.ptz"),
        x: 0.0,
        y: 0.0,
        width: 1.0,
        height: 1.0,
        angle: 0.0,
        output: out("selection.ptz"),
    })?;
    let selection = agent.inspect(&out("selection.ptz"))?;
    assert_eq!(selection["selection"]["width"], 1.0);

    let crop = agent.run(Operation::CropCanvas {
        path: out("selection.ptz"),
        x: 0.0,
        y: 0.0,
        width: 1.0,
        height: 1.0,
        output: out("selection-crop.ptz"),
    })?;
    let changes = crop["changes"].as_array().ok_or("crop changes missing")?;
    assert_eq!(changes.len(), 2, "{crop}");
    assert_eq!(changes[1]["field"], "selection");
    assert_eq!(changes[1]["from"]["width"], 1.0);
    assert!(changes[1]["to"].is_null());
    assert!(agent.inspect(&out("selection-crop.ptz"))?["selection"].is_null());

    let applied = agent.run(Operation::ApplyCrop {
        path: out("select-all.ptz"),
        x: 0.0,
        y: 0.0,
        width: 2.0,
        height: 1.0,
        rotation: None,
        target_width: None,
        target_height: None,
        delete_cropped_pixels: None,
        fill_background: None,
        output: out("selection-apply-crop.ptz"),
    })?;
    let changes = applied["changes"]
        .as_array()
        .ok_or("apply-crop changes missing")?;
    assert_eq!(changes.len(), 2, "{applied}");
    assert_eq!(changes[1]["field"], "selection");
    assert!(changes[1]["to"].is_null());

    agent.run(Operation::ClearSelection {
        path: out("selection.ptz"),
        output: out("no-selection.ptz"),
    })?;
    let cleared = agent.inspect(&out("no-selection.ptz"))?;
    assert!(cleared["selection"].is_null());
    Ok(())
}

#[test]
fn batch_operations_are_atomic_and_idempotent() -> Result<(), Box<dyn Error>> {
    let workspace = Workspace::new()?;
    let input = workspace.fixture("input.ptz")?;
    let agent = agent(&workspace)?;
    let out = |name: &str| workspace.path(name);

    agent.run(Operation::AddLayer {
        path: input.clone(),
        layer_id: "extra".into(),
        name: "Extra".into(),
        width: 2.0,
        height: 1.0,
        output: out("two-layers.ptz"),
    })?;
    let ids = vec!["raster-1".to_owned(), "extra".to_owned()];
    let result = agent.run(Operation::SetLayersOpacity {
        path: out("two-layers.ptz"),
        layer_ids: ids.clone(),
        opacity: 0.75,
        output: out("batch-opacity.ptz"),
    })?;
    assert_eq!(result["changed"], true);
    assert_eq!(result["changes"].as_array().map(Vec::len), Some(2));

    let document = agent.inspect(&out("batch-opacity.ptz"))?;
    assert_eq!(layer(&document, "raster-1")?["opacity"], 0.75);
    assert_eq!(layer(&document, "extra")?["opacity"], 0.75);

    let same = agent.run(Operation::SetLayersOpacity {
        path: out("batch-opacity.ptz"),
        layer_ids: ids.clone(),
        opacity: 0.75,
        output: out("batch-opacity-again.ptz"),
    })?;
    assert_eq!(same["changed"], false);

    agent.run(Operation::SetLayersVisibility {
        path: out("batch-opacity.ptz"),
        layer_ids: ids.clone(),
        visible: false,
        output: out("batch-visible.ptz"),
    })?;
    agent.run(Operation::SetLayersLocked {
        path: out("batch-visible.ptz"),
        layer_ids: ids.clone(),
        locked: true,
        output: out("batch-locked.ptz"),
    })?;
    agent.run(Operation::SetLayersBlendMode {
        path: out("batch-locked.ptz"),
        layer_ids: ids,
        mode: "screen".into(),
        output: out("batch-blend.ptz"),
    })?;
    let final_doc = agent.inspect(&out("batch-blend.ptz"))?;
    assert_eq!(layer(&final_doc, "extra")?["visible"], false);
    assert_eq!(layer(&final_doc, "extra")?["locked"], true);
    assert_eq!(layer(&final_doc, "extra")?["blend_mode"], "screen");
    Ok(())
}

#[test]
fn invalid_operation_inputs_are_refused() -> Result<(), Box<dyn Error>> {
    let workspace = Workspace::new()?;
    let input = workspace.fixture("input.ptz")?;
    let agent = agent(&workspace)?;
    let out = |name: &str| workspace.path(name);

    let opacity = agent
        .run(Operation::SetLayerOpacity {
            path: input.clone(),
            layer_id: "raster-1".into(),
            opacity: 1.5,
            output: out("bad-opacity.ptz"),
        })
        .map_err(|error| error.to_result("set_layer_opacity"))
        .unwrap_err();
    assert_eq!(error_code(&opacity), "invalid_input");

    let blend = agent
        .run(Operation::SetLayerBlendMode {
            path: input.clone(),
            layer_id: "raster-1".into(),
            mode: "glow".into(),
            output: out("bad-blend.ptz"),
        })
        .map_err(|error| error.to_result("set_layer_blend_mode"))
        .unwrap_err();
    assert_eq!(error_code(&blend), "invalid_input");

    let batch = agent
        .run(Operation::SetLayersOpacity {
            path: input,
            layer_ids: vec!["raster-1".into(), "missing".into()],
            opacity: 0.5,
            output: out("bad-batch.ptz"),
        })
        .map_err(|error| error.to_result("set_layers_opacity"))
        .unwrap_err();
    assert_eq!(error_code(&batch), "unknown_layer");
    assert!(!out("bad-batch.ptz").exists());
    Ok(())
}

#[test]
fn structural_pixel_operations_round_trip() -> Result<(), Box<dyn Error>> {
    let workspace = Workspace::new()?;
    let input = workspace.fixture("input.ptz")?;
    let agent = agent(&workspace)?;
    let out = |name: &str| workspace.path(name);

    agent.run(Operation::AddLayer {
        path: input.clone(),
        layer_id: "extra".into(),
        name: "Extra".into(),
        width: 2.0,
        height: 1.0,
        output: out("two.ptz"),
    })?;
    agent.run(Operation::DuplicateLayer {
        path: out("two.ptz"),
        layer_id: "raster-1".into(),
        new_id: "copy".into(),
        output: out("dup.ptz"),
    })?;
    let duplicated = agent.inspect(&out("dup.ptz"))?;
    assert_eq!(duplicated["layers"].as_array().map(Vec::len), Some(3));
    assert_eq!(layer(&duplicated, "copy")?["name"], "Raster copy");

    agent.run(Operation::MergeDown {
        path: out("dup.ptz"),
        layer_id: "extra".into(),
        new_id: "merged".into(),
        output: out("merged.ptz"),
    })?;
    let merged = agent.inspect(&out("merged.ptz"))?;
    assert_eq!(merged["layers"].as_array().map(Vec::len), Some(2));
    assert!(layer(&merged, "merged")?.is_object());

    agent.run(Operation::Flatten {
        path: out("merged.ptz"),
        new_id: "flat".into(),
        output: out("flat.ptz"),
    })?;
    let flat = agent.inspect(&out("flat.ptz"))?;
    assert_eq!(flat["layers"].as_array().map(Vec::len), Some(1));
    assert_eq!(layer(&flat, "flat")?["is_background"], true);

    let rendered = agent.run(Operation::Render {
        path: out("flat.ptz"),
        output: out("flat.png"),
    })?;
    assert_eq!(rendered["ok"], true);
    Ok(())
}

#[test]
fn merge_selected_bake_and_rasterize_noop() -> Result<(), Box<dyn Error>> {
    let workspace = Workspace::new()?;
    let input = workspace.fixture("input.ptz")?;
    let agent = agent(&workspace)?;
    let out = |name: &str| workspace.path(name);

    agent.run(Operation::AddLayer {
        path: input.clone(),
        layer_id: "extra".into(),
        name: "Extra".into(),
        width: 2.0,
        height: 1.0,
        output: out("two.ptz"),
    })?;
    agent.run(Operation::MergeSelected {
        path: out("two.ptz"),
        layer_ids: vec!["raster-1".into(), "extra".into()],
        new_id: "joined".into(),
        output: out("joined.ptz"),
    })?;
    let joined = agent.inspect(&out("joined.ptz"))?;
    assert_eq!(joined["layers"].as_array().map(Vec::len), Some(1));

    agent.run(Operation::SetLayerAdjustment {
        path: out("joined.ptz"),
        layer_id: "joined".into(),
        brightness: 0.2,
        contrast: 0.0,
        saturation: 0.0,
        output: out("adjusted.ptz"),
    })?;
    let adjusted = agent.inspect(&out("adjusted.ptz"))?;
    assert_eq!(layer(&adjusted, "joined")?["has_adjustments"], true);

    let baked = agent.run(Operation::ApplyBasicAdjustment {
        path: out("adjusted.ptz"),
        layer_id: "joined".into(),
        output: out("baked.ptz"),
    })?;
    assert_eq!(baked["changed"], true);
    let after = agent.inspect(&out("baked.ptz"))?;
    assert_eq!(layer(&after, "joined")?["basic_adjustment"], Value::Null);

    let raster_noop = agent.run(Operation::RasterizeLayer {
        path: out("baked.ptz"),
        layer_id: "joined".into(),
        output: out("no-raster.ptz"),
    })?;
    assert_eq!(raster_noop["changed"], false);
    Ok(())
}

#[test]
fn merge_down_refuses_a_top_blend_layer() -> Result<(), Box<dyn Error>> {
    // Red: the guard checked only the lower layer, so a Multiply top layer was
    // baked as Normal against a backdrop the pair composite omitted.
    // Green: the merge is refused before the bake and no output is written.
    let workspace = Workspace::new()?;
    let input = workspace.fixture("input.ptz")?;
    let agent = agent(&workspace)?;
    let out = |name: &str| workspace.path(name);

    agent.run(Operation::AddLayer {
        path: input.clone(),
        layer_id: "top".into(),
        name: "Top".into(),
        width: 2.0,
        height: 1.0,
        output: out("two.ptz"),
    })?;
    agent.run(Operation::SetLayerBlendMode {
        path: out("two.ptz"),
        layer_id: "top".into(),
        mode: "multiply".into(),
        output: out("blend.ptz"),
    })?;
    let error = agent
        .run(Operation::MergeDown {
            path: out("blend.ptz"),
            layer_id: "top".into(),
            new_id: "merged".into(),
            output: out("merged.ptz"),
        })
        .expect_err("a top blend layer must not merge");
    assert_eq!(error.code, "invalid_input");
    assert!(!out("merged.ptz").exists());
    Ok(())
}

#[test]
fn apply_crop_discards_outside_pixels() -> Result<(), Box<dyn Error>> {
    let workspace = Workspace::new()?;
    let input = workspace.fixture("input.ptz")?;
    let agent = agent(&workspace)?;
    let out = |name: &str| workspace.path(name);

    let result = agent.run(Operation::ApplyCrop {
        rotation: None,
        target_width: None,
        target_height: None,
        delete_cropped_pixels: None,
        fill_background: None,
        path: input.clone(),
        x: 0.0,
        y: 0.0,
        width: 1.0,
        height: 1.0,
        output: out("cropped.ptz"),
    })?;
    assert_eq!(result["changed"], true);
    let cropped = agent.inspect(&out("cropped.ptz"))?;
    assert_eq!(cropped["dimensions"]["width"], 1);
    assert_eq!(cropped["dimensions"]["height"], 1);

    // Red: cropped.png and uncropped.png differ only in size, so byte
    // inequality also held for a viewport clip. Green: after restoring the
    // original canvas size, the kept pixel survives and the removed pixel is
    // transparent, which a clip alone cannot produce.
    agent.run(Operation::ResizeCanvas {
        path: out("cropped.ptz"),
        width: 2.0,
        height: 1.0,
        output: out("expanded.ptz"),
    })?;
    let files = photrez::services::file_io::RootFileIo::new(
        std::slice::from_ref(&workspace.root),
        std::slice::from_ref(&workspace.root),
    )?;
    let expanded =
        photrez::services::document::load_document_candidate(&files, &out("expanded.ptz"))?;
    let (width, height, pixels) = expanded.canonical_rgba();
    assert_eq!((width, height), (2, 1));
    let original = photrez::services::document::load_document_candidate(&files, &input)?;
    assert_eq!(&pixels[0..4], &original.canonical_rgba().2[0..4]);
    assert_eq!(&pixels[4..8], &[0, 0, 0, 0]);

    // `delete_cropped_pixels: false` keeps the hidden pixel, so expanding the
    // canvas again brings it back instead of the transparent value above.
    agent.run(Operation::ApplyCrop {
        rotation: None,
        target_width: None,
        target_height: None,
        delete_cropped_pixels: Some(false),
        fill_background: None,
        path: input.clone(),
        x: 0.0,
        y: 0.0,
        width: 1.0,
        height: 1.0,
        output: out("preserved-crop.ptz"),
    })?;
    agent.run(Operation::ResizeCanvas {
        path: out("preserved-crop.ptz"),
        width: 2.0,
        height: 1.0,
        output: out("preserved-expanded.ptz"),
    })?;
    let preserved = photrez::services::document::load_document_candidate(
        &files,
        &out("preserved-expanded.ptz"),
    )?;
    let (_, _, preserved_pixels) = preserved.canonical_rgba();
    assert_eq!(
        &preserved_pixels[4..8],
        &original.canonical_rgba().2[4..8],
        "delete_cropped_pixels: false must keep the pixel outside the crop"
    );

    let idempotent = agent.run(Operation::ApplyCrop {
        rotation: None,
        target_width: None,
        target_height: None,
        delete_cropped_pixels: None,
        fill_background: None,
        path: out("cropped.ptz"),
        x: 0.0,
        y: 0.0,
        width: 1.0,
        height: 1.0,
        output: out("cropped-again.ptz"),
    })?;
    // A full-canvas crop is destructive by default: it reaches core even when
    // the rectangle is unchanged, so repeated calls still report a change.
    assert_eq!(idempotent["changed"], true);
    Ok(())
}

#[test]
fn cli_help_and_version_are_available() -> Result<(), Box<dyn Error>> {
    let binary = env!("CARGO_BIN_EXE_photrez-agent");
    let version = Command::new(binary).arg("--version").output()?;
    assert!(version.status.success());
    assert!(String::from_utf8_lossy(&version.stdout).contains("photrez-agent"));

    let help = Command::new(binary).arg("--help").output()?;
    assert!(help.status.success());
    let text = String::from_utf8_lossy(&help.stdout);
    assert!(text.contains("set-layer-opacity"));
    assert!(text.contains("batch") || text.contains("set-layers-opacity"));
    assert!(text.contains("duplicate-layers"));
    assert!(text.contains("delete-layers"));
    assert!(text.contains("invert-selection"));
    assert!(text.contains("add-text-layer"));
    assert!(text.contains("add-shape-layer"));
    assert!(text.contains("create-document"));
    assert!(text.contains("add-image-layer"));
    assert!(text.contains("paint-gradient"));
    let shape_help = Command::new(binary)
        .args(["add-shape-layer", "--help"])
        .output()?;
    assert!(shape_help.status.success());
    assert!(
        String::from_utf8_lossy(&shape_help.stdout).contains("fill_gradient"),
        "add-shape-layer help must list fill_gradient"
    );
    let text_help = Command::new(binary)
        .args(["add-text-layer", "--help"])
        .output()?;
    assert!(text_help.status.success());
    let text_help = String::from_utf8_lossy(&text_help.stdout);
    for flag in [
        "stroke_width",
        "stroke_color",
        "stroke_align",
        "underline",
        "strikethrough",
        "uppercase",
    ] {
        assert!(
            text_help.contains(flag),
            "add-text-layer help must list {flag}"
        );
    }
    let crop_help = Command::new(binary)
        .args(["apply-crop", "--help"])
        .output()?;
    assert!(crop_help.status.success());
    let crop_help = String::from_utf8_lossy(&crop_help.stdout);
    for flag in [
        "rotation",
        "target_width",
        "target_height",
        "delete_cropped_pixels",
        "fill_background",
    ] {
        assert!(crop_help.contains(flag), "apply-crop help must list {flag}");
    }
    Ok(())
}

#[test]
fn cli_crop_rejects_malformed_flags_and_parses_numbers() -> Result<(), Box<dyn Error>> {
    // Red: "flase" was treated as absent and applied the destructive default;
    // CLI numbers arrived as strings, were dropped, and the crop size was used.
    // Green: malformed values fail before cropping and numeric strings apply.
    let workspace = Workspace::new()?;
    let input = workspace.fixture("input.ptz")?;
    let root = workspace.root_arg();
    let binary = env!("CARGO_BIN_EXE_photrez-agent");
    let source = input.to_string_lossy().into_owned();

    let bad_output = workspace.path("bad-flag.ptz");
    let bad_arg = bad_output.to_string_lossy().into_owned();
    let bad = Command::new(binary)
        .args([
            "apply-crop",
            "--read-root",
            &root,
            "--write-root",
            &root,
            "--x",
            "0",
            "--y",
            "0",
            "--width",
            "2",
            "--height",
            "1",
            "--delete_cropped_pixels",
            "flase",
            "--json",
            &source,
            &bad_arg,
        ])
        .output()?;
    assert!(!bad.status.success(), "malformed boolean must fail");
    assert!(
        !bad_output.exists(),
        "malformed boolean must not write output"
    );

    let sized = workspace.path("sized.ptz");
    let sized_arg = sized.to_string_lossy().into_owned();
    let ok = Command::new(binary)
        .args([
            "apply-crop",
            "--read-root",
            &root,
            "--write-root",
            &root,
            "--x",
            "0",
            "--y",
            "0",
            "--width",
            "2",
            "--height",
            "1",
            "--target_width",
            "4",
            "--target_height",
            "3",
            "--json",
            &source,
            &sized_arg,
        ])
        .output()?;
    assert!(
        ok.status.success(),
        "{}",
        String::from_utf8_lossy(&ok.stderr)
    );
    let result: Value = serde_json::from_slice(&ok.stdout)?;
    assert_eq!(result["ok"], true);
    let document = agent(&workspace)?.inspect(&sized)?;
    assert_eq!(document["dimensions"]["width"], 4.0);
    assert_eq!(document["dimensions"]["height"], 3.0);
    Ok(())
}

#[test]
fn live_cli_stops_waiting_on_a_stalled_bridge() -> Result<(), Box<dyn Error>> {
    // Red: read_line waited forever on a bridge that never answered. Green:
    // the live CLI reports a timeout instead of blocking its caller.
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    let port = listener.local_addr()?.port();
    std::thread::spawn(move || {
        if let Ok((stream, _)) = listener.accept() {
            std::thread::sleep(Duration::from_secs(10));
            drop(stream);
        }
    });

    // Red: a PID-named directory was shared with another run and never removed.
    // Green: the fixture claims its own directory and keeps it alive until the
    // stalled child has been observed and its output reaped.
    let workspace = Workspace::new()?;
    let handshake_path = workspace.path("stalled-handshake.json");
    fs::write(
        &handshake_path,
        json!({"session_id": "s", "token": "t", "port": port}).to_string(),
    )?;

    let binary = env!("CARGO_BIN_EXE_photrez-agent");
    let handshake = handshake_path.to_string_lossy().into_owned();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(
            Command::new(binary)
                .args([
                    "live",
                    "--handshake",
                    handshake.as_str(),
                    "--method",
                    "state",
                ])
                .output(),
        );
    });
    let output = rx
        .recv_timeout(Duration::from_secs(15))
        .expect("a stalled bridge must not block the live CLI")?;
    assert!(!output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("timed out"), "{stdout}");
    Ok(())
}

#[test]
fn live_ui_snapshot_reports_real_controls() -> Result<(), Box<dyn Error>> {
    let app = launch_live_inner("snapshot", Some("write"), false, true)?;
    if !live_a11y_ready(&app.handshake)? {
        eprintln!("SKIP live UI snapshot: no accessibility tree on this platform");
        return Ok(());
    }
    let result = live_request(
        &app.handshake,
        raw_body(&app.handshake, "ui-snapshot", json!({})),
        live_deadline(),
    )?;
    assert_eq!(result["ok"], true);
    let controls = result["result"]["controls"]
        .as_array()
        .ok_or("controls missing")?;
    assert!(!controls.is_empty());
    assert!(controls.iter().any(|control| {
        let role = control["role"].as_str().unwrap_or("");
        role != "Window" && role != "unknown"
    }));
    assert!(result["result"]["a11y_active"].as_bool().unwrap_or(false));
    assert_eq!(result["result"]["bounds_available"], false);
    assert!(
        result["result"]["bounds_note"]
            .as_str()
            .is_some_and(|text| text.contains("debug"))
    );
    assert!(controls.iter().all(|control| control["bounds"].is_null()));
    assert!(result["result"]["command_availability"].is_object());
    assert_eq!(result["result"]["command_availability"]["undo"], false);
    assert_eq!(result["result"]["command_availability"]["redo"], false);

    let enablement = result["result"]["command_enablement"]
        .as_object()
        .ok_or("command_enablement missing")?;
    assert_eq!(enablement["set_layer_visibility"]["available"], true);
    assert!(enablement["set_layer_visibility"]["reason"].is_null());
    assert_eq!(enablement["undo"]["available"], false);
    assert!(
        enablement["undo"]["reason"]
            .as_str()
            .is_some_and(|text| !text.is_empty())
    );
    assert_eq!(enablement["redo"]["available"], false);
    assert!(
        enablement["redo"]["reason"]
            .as_str()
            .is_some_and(|text| !text.is_empty())
    );

    let available = result["result"]["available_commands"]
        .as_array()
        .ok_or("available_commands missing")?;
    let unavailable = result["result"]["unavailable_commands"]
        .as_array()
        .ok_or("unavailable_commands missing")?;
    assert!(available.iter().any(|name| name == "set_layer_visibility"));
    assert!(!available.iter().any(|name| name == "undo"));
    assert!(!available.iter().any(|name| name == "redo"));
    // The fixture document's active layer is a raster, so rasterize is
    // unavailable as well as undo and redo.
    let unavailable_names: Vec<_> = unavailable
        .iter()
        .filter_map(|entry| entry["name"].as_str())
        .collect();
    for name in ["undo", "redo", "rasterize_layer"] {
        assert!(
            unavailable_names.contains(&name),
            "unavailable_commands must name {name}: {result}"
        );
    }
    assert!(unavailable.iter().all(|entry| {
        entry["name"].as_str().is_some()
            && entry["reason"]
                .as_str()
                .is_some_and(|text| !text.is_empty())
    }));
    assert!(result["result"]["active_document_id"].as_str().is_some());
    assert!(result["result"]["active_layer_id"].as_str().is_some());
    assert!(controls.iter().all(|control| control["bounds"].is_null()));

    // Use the path exposed by the launcher instead of rebuilding it from the
    // process id; the launcher owns a fresh workspace for this child.
    let handshake_path = app.handshake_path.clone();
    let via_cli = run_live_cli(&handshake_path, &["--method", "ui-snapshot"])?;
    assert_eq!(via_cli["ok"], true);

    let document_id = result["result"]["active_document_id"]
        .as_str()
        .ok_or("active document id missing")?;
    let layer_id = result["result"]["active_layer_id"]
        .as_str()
        .ok_or("active layer id missing")?;
    let state = live_request(
        &app.handshake,
        raw_body(&app.handshake, "state", json!({})),
        live_deadline(),
    )?;
    let generation = state["result"]["session_generation"]
        .as_u64()
        .ok_or("session generation missing")?;
    let changed = run_live_cli(
        &handshake_path,
        &[
            "--method",
            "set-layer-visibility",
            "--layer",
            layer_id,
            "--visible",
            "false",
            "--expected-version",
            "0",
            "--document-id",
            document_id,
            "--session-generation",
            &generation.to_string(),
        ],
    )?;
    assert_eq!(changed["ok"], true);
    let after_edit = live_request(
        &app.handshake,
        raw_body(&app.handshake, "ui-snapshot", json!({})),
        live_deadline(),
    )?;
    assert_eq!(after_edit["result"]["command_availability"]["undo"], true);
    let after_available = after_edit["result"]["available_commands"]
        .as_array()
        .ok_or("available_commands missing after edit")?;
    assert!(after_available.iter().any(|name| name == "undo"));
    assert_eq!(
        after_edit["result"]["command_enablement"]["undo"]["available"],
        true
    );
    assert!(after_edit["result"]["command_enablement"]["undo"]["reason"].is_null());
    let after_unavailable = after_edit["result"]["unavailable_commands"]
        .as_array()
        .ok_or("unavailable_commands missing after edit")?;
    assert!(
        !after_unavailable
            .iter()
            .any(|entry| entry["name"] == "undo")
    );

    let after_state = live_request(
        &app.handshake,
        raw_body(&app.handshake, "state", json!({})),
        live_deadline(),
    )?;
    let current = after_state["result"]["document_version"]
        .as_u64()
        .ok_or("version missing")?;
    let undone = live_request(
        &app.handshake,
        raw_body(&app.handshake, "undo", json!({"expected_version": current})),
        live_deadline(),
    )?;
    assert_eq!(undone["ok"], true);
    let after_undo = live_request(
        &app.handshake,
        raw_body(&app.handshake, "ui-snapshot", json!({})),
        live_deadline(),
    )?;
    assert_eq!(
        after_undo["result"]["command_enablement"]["undo"]["available"],
        false
    );
    assert_eq!(
        after_undo["result"]["command_enablement"]["redo"]["available"],
        true
    );
    drop(app);

    let no_document = launch_live_with_open("no-document", Some("write"), false, true, None)?;
    // Red: this instance's first snapshot was read before its tree was ready,
    // so command availability could be empty for the wrong reason. Green: wait
    // on this instance with the bounded helper and assert it is ready first.
    assert!(
        live_a11y_ready(&no_document.handshake)?,
        "no accessibility tree for the no-document instance"
    );
    let result = live_request(
        &no_document.handshake,
        raw_body(&no_document.handshake, "ui-snapshot", json!({})),
        live_deadline(),
    )?;
    assert_eq!(result["ok"], true);
    assert_eq!(result["result"]["active_document_id"], Value::Null);
    assert_eq!(result["result"]["active_layer_id"], Value::Null);
    assert_eq!(
        result["result"]["available_commands"]
            .as_array()
            .map(Vec::len),
        Some(0)
    );
    let unavailable = result["result"]["unavailable_commands"]
        .as_array()
        .ok_or("unavailable_commands missing without a document")?;
    assert_eq!(unavailable.len(), 22);
    assert!(
        unavailable
            .iter()
            .all(|entry| entry["reason"] == "No document is open")
    );
    drop(no_document);

    let inactive = launch_live("inactive", Some("read"), false)?;
    let result = live_request(
        &inactive.handshake,
        raw_body(&inactive.handshake, "ui-snapshot", json!({})),
        live_deadline(),
    )?;
    assert_eq!(result["error"]["code"], "ui_unavailable");
    assert!(
        result["error"]["next_action"]
            .as_str()
            .is_some_and(|text| !text.is_empty())
    );

    let no_read = launch_live("no-read", None, false)?;
    let result = live_request(
        &no_read.handshake,
        raw_body(&no_read.handshake, "ui-snapshot", json!({})),
        live_deadline(),
    )?;
    assert_eq!(result["error"]["code"], "consent_required");
    assert_eq!(
        result["error"]["next_action"],
        "Grant read or write access in the editor consent dialog."
    );
    drop(no_read);
    Ok(())
}

struct DestructiveMcp {
    child: std::process::Child,
    lines: ResponseLines,
    next_id: u64,
}

impl DestructiveMcp {
    fn start_with_ttl(
        workspace: &Workspace,
        allow: bool,
        ttl_ms: Option<&str>,
    ) -> Result<Self, Box<dyn Error>> {
        let binary = env!("CARGO_BIN_EXE_photrez-agent");
        let root = workspace.root_arg();
        let mut command = Command::new(binary);
        command.args(["mcp", "--read-root", &root, "--write-root", &root]);
        if allow {
            command.arg("--allow-destructive");
        }
        if let Some(ttl) = ttl_ms {
            command.env("PHOTREZ_DESTRUCTIVE_TTL_MS", ttl);
        }
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| std::io::Error::other("MCP stdout is not piped"))?;
        let mut session = Self {
            child,
            lines: spawn_response_reader(stdout),
            next_id: 1,
        };
        session.call("initialize", json!({"protocolVersion":"2026-07-28","capabilities":{},"clientInfo":{"name":"destructive-test","version":"0"}}))?;
        session.notify("notifications/initialized")?;
        Ok(session)
    }

    fn call(&mut self, method: &str, params: Value) -> Result<Value, Box<dyn Error>> {
        let id = self.next_id;
        self.next_id += 1;
        // Red: every unmatched frame restarted the 30-second wait, so a peer
        // could keep the caller waiting forever. Green: one deadline bounds the
        // whole call; each receive gets only the remaining time.
        let deadline = std::time::Instant::now() + MCP_RESPONSE_TIMEOUT;
        let mut stdin = self
            .child
            .stdin
            .take()
            .ok_or_else(|| std::io::Error::other("MCP stdin is not piped"))?;
        writeln!(
            stdin,
            "{}",
            json!({"jsonrpc":"2.0","id":id,"method":method,"params":params})
        )?;
        self.child.stdin = Some(stdin);
        loop {
            // Red: a frame already queued was returned even after the deadline
            // passed, so unmatched frames could extend a call past its bound.
            // Green: expiry takes the timeout cleanup path before any receive;
            // a matching reply still returns before the deadline.
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            if remaining.is_zero() {
                return Err(mcp_response_timeout(id, &mut self.child));
            }
            let value = next_response(&self.lines, &mut self.child, id, remaining)?;
            if value["id"] == id {
                return Ok(value);
            }
        }
    }

    fn notify(&mut self, method: &str) -> Result<(), Box<dyn Error>> {
        let mut stdin = self
            .child
            .stdin
            .take()
            .ok_or_else(|| std::io::Error::other("MCP stdin is not piped"))?;
        writeln!(stdin, "{}", json!({"jsonrpc":"2.0","method":method}))?;
        self.child.stdin = Some(stdin);
        Ok(())
    }

    fn tool(&mut self, name: &str, arguments: Value) -> Result<Value, Box<dyn Error>> {
        self.call("tools/call", json!({"name": name, "arguments": arguments}))
    }

    fn start(workspace: &Workspace, allow: bool) -> Result<Self, Box<dyn Error>> {
        Self::start_with_ttl(workspace, allow, None)
    }
}

impl Drop for DestructiveMcp {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn destructive_result(call: Value) -> Result<Value, Box<dyn Error>> {
    let text = call["result"]["content"][0]["text"]
        .as_str()
        .ok_or("tool response text missing")?;
    Ok(serde_json::from_str(text)?)
}

fn destructive_code(call: Value) -> Result<String, Box<dyn Error>> {
    let value = destructive_result(call)?;
    Ok(value["error"]["code"]
        .as_str()
        .unwrap_or("MISSING_ERROR_CODE")
        .to_owned())
}

fn destructive_token(
    session: &mut DestructiveMcp,
    operation: &str,
    path: &str,
) -> Result<String, Box<dyn Error>> {
    let call = session.tool(
        "prepare_destructive",
        json!({"operation": operation, "path": path}),
    )?;
    let value = destructive_result(call)?;
    if value["ok"] != true {
        return Err(format!("prepare failed: {value}").into());
    }
    Ok(value["result"]["confirmation_token"]
        .as_str()
        .ok_or("confirmation token missing")?
        .to_owned())
}

#[test]
fn destructive_operations_require_opt_in_and_recovery() -> Result<(), Box<dyn Error>> {
    let workspace = Workspace::new()?;
    let source = workspace.fixture("source.ptz")?;
    let target = workspace.path("target.ptz");
    fs::write(&target, b"original target")?;
    let original = fs::read(&target)?;
    let target_path = target.to_string_lossy().into_owned();
    let source_path = source.to_string_lossy().into_owned();

    let mut denied = DestructiveMcp::start(&workspace, false)?;
    let call = denied.tool("delete_file", json!({"path": target_path}))?;
    assert_eq!(destructive_code(call)?, "destructive_not_allowed");
    assert_eq!(fs::read(&target)?, original);
    drop(denied);

    let mut session = DestructiveMcp::start(&workspace, true)?;
    let token = destructive_token(&mut session, "delete_file", &target_path)?;

    let call = session.tool(
        "overwrite_file",
        json!({"source": source_path, "path": target_path, "confirmation_token": token}),
    )?;
    assert_eq!(destructive_code(call)?, "confirmation_mismatch");
    assert_eq!(fs::read(&target)?, original);

    let call = session.tool(
        "delete_file",
        json!({"path": target_path, "confirmation_token": token}),
    )?;
    let value = destructive_result(call)?;
    assert_eq!(value["ok"], true, "{value}");
    let entry_id = value["result"]["entry_id"]
        .as_str()
        .ok_or("entry id missing")?
        .to_owned();
    assert!(!target.exists());
    let quarantine = workspace.path(".photrez-quarantine");
    assert!(quarantine.join(format!("{entry_id}.bin")).exists());
    assert!(quarantine.join(format!("{entry_id}.json")).exists());

    let call = session.tool(
        "delete_file",
        json!({"path": target_path, "confirmation_token": token}),
    )?;
    assert_eq!(destructive_code(call)?, "confirmation_replay");

    let call = session.tool("restore_quarantine", json!({"entry_id": entry_id}))?;
    let value = destructive_result(call)?;
    assert_eq!(value["ok"], true, "{value}");
    assert_eq!(fs::read(&target)?, original);
    assert!(!quarantine.join(format!("{entry_id}.bin")).exists());
    Ok(())
}

#[test]
fn destructive_operations_require_a_confirmation_token() -> Result<(), Box<dyn Error>> {
    let workspace = Workspace::new()?;
    let target = workspace.path("target.ptz");
    fs::write(&target, b"still here")?;
    let target_path = target.to_string_lossy().into_owned();

    let mut session = DestructiveMcp::start(&workspace, true)?;
    let call = session.tool("delete_file", json!({"path": target_path}))?;
    assert_eq!(destructive_code(call)?, "confirmation_required");

    let call = session.tool("overwrite_file", json!({"path": target_path}))?;
    assert_eq!(destructive_code(call)?, "invalid_input");

    let source = workspace.fixture("source.ptz")?;
    let source_path = source.to_string_lossy().into_owned();
    let call = session.tool(
        "overwrite_file",
        json!({"source": source_path, "path": target_path}),
    )?;
    assert_eq!(destructive_code(call)?, "confirmation_required");

    let call = session.tool("restore_quarantine", json!({}))?;
    assert_eq!(destructive_code(call)?, "invalid_input");
    assert_eq!(fs::read(&target)?, b"still here");
    Ok(())
}

#[test]
fn destructive_overwrite_keeps_the_old_file_and_refuses_occupied_restore()
-> Result<(), Box<dyn Error>> {
    let workspace = Workspace::new()?;
    let source = workspace.fixture("source.ptz")?;
    let target = workspace.path("target.ptz");
    fs::write(&target, b"old target")?;
    let source_bytes = fs::read(&source)?;
    let target_path = target.to_string_lossy().into_owned();
    let source_path = source.to_string_lossy().into_owned();

    let mut session = DestructiveMcp::start(&workspace, true)?;
    let token = destructive_token(&mut session, "overwrite_file", &target_path)?;
    let call = session.tool(
        "overwrite_file",
        json!({"source": source_path, "path": target_path, "confirmation_token": token}),
    )?;
    let value = destructive_result(call)?;
    assert_eq!(value["ok"], true, "{value}");
    assert_eq!(fs::read(&target)?, source_bytes);
    let entry_id = value["result"]["entry_id"]
        .as_str()
        .ok_or("entry id missing")?
        .to_owned();

    let call = session.tool("restore_quarantine", json!({"entry_id": entry_id}))?;
    assert_eq!(destructive_code(call)?, "output_exists");
    assert_eq!(fs::read(&target)?, source_bytes);
    Ok(())
}

#[test]
fn destructive_confirmation_expires_and_staging_failure_keeps_original()
-> Result<(), Box<dyn Error>> {
    // The agent reads the TTL override only in debug builds. The expiry case
    // is meaningful there; staging failure must still run in release builds.
    if cfg!(debug_assertions) {
        let workspace = Workspace::new()?;
        let target = workspace.path("target.ptz");
        fs::write(&target, b"keep me")?;
        let original = fs::read(&target)?;
        let target_path = target.to_string_lossy().into_owned();

        let mut session = DestructiveMcp::start_with_ttl(&workspace, true, Some("1"))?;
        let token = destructive_token(&mut session, "delete_file", &target_path)?;
        std::thread::sleep(std::time::Duration::from_millis(20));
        let call = session.tool(
            "delete_file",
            json!({"path": target_path, "confirmation_token": token}),
        )?;
        assert_eq!(destructive_code(call)?, "confirmation_expired");
        assert_eq!(fs::read(&target)?, original);
    }

    let workspace2 = Workspace::new()?;
    fs::write(workspace2.path(".photrez-quarantine"), b"not a directory")?;
    let file = workspace2.path("file.ptz");
    fs::write(&file, b"untouched")?;
    let file_path = file.to_string_lossy().into_owned();
    let mut session2 = DestructiveMcp::start(&workspace2, true)?;
    let token2 = destructive_token(&mut session2, "delete_file", &file_path)?;
    let call = session2.tool(
        "delete_file",
        json!({"path": file_path, "confirmation_token": token2}),
    )?;
    assert_eq!(destructive_code(call)?, "recovery_failed");
    assert_eq!(fs::read(&file)?, b"untouched");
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

struct LiveApp {
    child: std::process::Child,
    // Held only to keep the private directory alive until the child is reaped.
    _workspace: Workspace,
    handshake: Value,
    handshake_path: PathBuf,
}

impl Drop for LiveApp {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn launch_live_inner(
    name: &str,
    consent: Option<&str>,
    expired: bool,
    a11y: bool,
) -> Result<LiveApp, Box<dyn Error>> {
    launch_live_seeded(name, consent, expired, a11y)
}

fn launch_live_with_open(
    name: &str,
    consent: Option<&str>,
    expired: bool,
    a11y: bool,
    open: Option<&Path>,
) -> Result<LiveApp, Box<dyn Error>> {
    launch_live_app(name, consent, expired, a11y, open, false)
}

/// Launch with a fixture document, for the bridge tests that need one open.
fn launch_live_seeded(
    name: &str,
    consent: Option<&str>,
    expired: bool,
    a11y: bool,
) -> Result<LiveApp, Box<dyn Error>> {
    launch_live_app(name, consent, expired, a11y, None, true)
}

fn launch_live_app(
    name: &str,
    consent: Option<&str>,
    expired: bool,
    a11y: bool,
    open: Option<&Path>,
    seed_document: bool,
) -> Result<LiveApp, Box<dyn Error>> {
    // Red: the launcher removed and recreated a PID-named directory it did not
    // own, so a parallel run could delete another run's handshake. Green: the
    // workspace claims a private directory and LiveApp keeps it until the
    // child has stopped.
    let workspace = Workspace::new()?;
    let seeded;
    let open = if open.is_none() && seed_document {
        seeded = workspace.fixture("startup.ptz")?;
        Some(seeded.as_path())
    } else {
        open
    };
    let handshake_path = workspace.path("handshake.json");
    let cache = workspace.path("cache");
    let config = workspace.path("config");
    fs::create_dir_all(&cache)?;
    fs::create_dir_all(&config)?;

    let mut command = Command::new(env!("CARGO_BIN_EXE_photrez"));
    command
        .env("PHOTREZ_AGENT_BRIDGE_FILE", &handshake_path)
        .env("LOCALAPPDATA", &cache)
        .env("APPDATA", &config)
        .env("XDG_CACHE_HOME", &cache)
        .env("XDG_CONFIG_HOME", &config)
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if let Some(path) = open {
        command.arg("--open").arg(path);
    }
    if let Some(value) = consent {
        command.env("PHOTREZ_AGENT_BRIDGE_TEST_CONSENT", value);
    } else {
        command.env_remove("PHOTREZ_AGENT_BRIDGE_TEST_CONSENT");
    }
    if expired {
        command.env("PHOTREZ_AGENT_BRIDGE_TEST_CONSENT_EXPIRED", "1");
    } else {
        command.env_remove("PHOTREZ_AGENT_BRIDGE_TEST_CONSENT_EXPIRED");
    }
    if a11y {
        command.env("GPUI_A11Y_ACTIVE", "1");
    } else {
        command.env_remove("GPUI_A11Y_ACTIVE");
    }
    // Own the child from the moment it spawns. LiveApp's Drop kills and reaps
    // it, so a failed handshake cannot leave a running editor behind.
    let mut app = LiveApp {
        child: command.spawn()?,
        _workspace: workspace,
        handshake: Value::Null,
        handshake_path: handshake_path.clone(),
    };

    // The editor writes the handshake in place. A reader can observe a partial
    // JSON document, so wait until the file parses rather than until it exists.
    let mut handshake = None;
    for _ in 0..120 {
        if let Ok(text) = fs::read_to_string(&app.handshake_path)
            && let Ok(value) = serde_json::from_str(&text)
        {
            handshake = Some(value);
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    app.handshake = handshake.ok_or_else(|| -> Box<dyn Error> {
        format!("{name}: bridge handshake file was not written").into()
    })?;
    let port = app.handshake["port"]
        .as_u64()
        .ok_or("handshake port missing")? as u16;
    for _ in 0..40 {
        if TcpStream::connect(("127.0.0.1", port)).is_ok() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    Ok(app)
}

fn launch_live(
    name: &str,
    consent: Option<&str>,
    expired: bool,
) -> Result<LiveApp, Box<dyn Error>> {
    launch_live_inner(name, consent, expired, false)
}

/// A reply lost after a write was sent leaves an indeterminate outcome. Use
/// the stalled-write shape so callers never mistake a retry for a refusal.
fn indeterminate_live_write() -> Value {
    json!({
        "error": {
            "code": "unknown_outcome",
            "message": "The write reply was lost; the write may have been applied",
        },
        "write_may_have_applied": true,
    })
}

fn live_request(
    handshake: &Value,
    body: Value,
    deadline: std::time::Instant,
) -> Result<Value, Box<dyn Error>> {
    let port = handshake["port"].as_u64().ok_or("handshake port missing")? as u16;
    let address = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    let method = body["method"].as_str().unwrap_or("");
    let mut last_error = None;
    for _ in 0..20 {
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        if remaining.is_zero() {
            return Err(format!("bridge request deadline expired: {last_error:?}").into());
        }
        match TcpStream::connect_timeout(&address, remaining) {
            Ok(mut stream) => {
                let remaining = deadline.saturating_duration_since(std::time::Instant::now());
                if remaining.is_zero() {
                    return Err("bridge request deadline expired before read".into());
                }
                if stream.set_read_timeout(Some(remaining)).is_err() {
                    continue;
                }
                if writeln!(stream, "{}", body).is_err() {
                    // A send error cannot prove the request never reached the
                    // bridge, so a write must report the unknown outcome
                    // instead of resending with its original expected_version.
                    if is_live_write(method) {
                        return Ok(indeterminate_live_write());
                    }
                    last_error = Some("write failed".to_owned());
                    std::thread::sleep(Duration::from_millis(100));
                    continue;
                }
                // Past this point the request is on the wire.
                let mut line = String::new();
                if BufReader::new(stream).read_line(&mut line).is_err() || line.is_empty() {
                    // Red: retry resent the body with its original
                    // expected_version; an applied write then looked like a
                    // version conflict. Green: report the unknown outcome.
                    if is_live_write(method) {
                        return Ok(indeterminate_live_write());
                    }
                    last_error = Some("read failed".to_owned());
                    std::thread::sleep(Duration::from_millis(100));
                    continue;
                }
                let value: Value = match serde_json::from_str(line.trim()) {
                    Ok(value) => value,
                    Err(_) if is_live_write(method) => {
                        return Ok(indeterminate_live_write());
                    }
                    Err(error) => return Err(error.into()),
                };
                // Red: a snapshot read after the deadline still reported a usable
                // tree. Green: reject it so readiness ends with its deadline.
                if body["method"] == "ui-snapshot"
                    && value["ok"] == true
                    && std::time::Instant::now() > deadline
                {
                    return Err("ui-snapshot arrived after the readiness deadline".into());
                }
                if body["method"] == "state"
                    && let Some(key) = body["session_id"].as_str()
                {
                    remember_document_id(key, &value);
                }
                return Ok(value);
            }
            Err(error) => {
                last_error = Some(error.to_string());
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    }
    Err(format!("bridge request failed after retries: {last_error:?}").into())
}

fn raw_body(handshake: &Value, method: &str, params: Value) -> Value {
    let mut params = params;
    if is_live_write(method)
        && let Some(key) = handshake["session_id"].as_str()
    {
        if params.get("document_id").is_none()
            && let Some(id) = remembered_document_id(key)
        {
            params["document_id"] = json!(id);
        }
        if params.get("session_generation").is_none()
            && let Some(generation) = remembered_generation(key)
        {
            params["session_generation"] = json!(generation);
        }
    }
    json!({
        "session_id": handshake["session_id"],
        "token": handshake["token"],
        "method": method,
        "params": params,
    })
}

fn run_live_cli(handshake_path: &std::path::Path, args: &[&str]) -> Result<Value, Box<dyn Error>> {
    let binary = env!("CARGO_BIN_EXE_photrez-agent");
    let path = handshake_path.to_string_lossy();
    let mut command = Command::new(binary);
    command
        .arg("live")
        .arg("--handshake")
        .arg(path.as_ref())
        .args(args);
    let output = command.output()?;
    Ok(serde_json::from_slice(&output.stdout)?)
}

#[test]
fn live_viewport_operations() -> Result<(), Box<dyn Error>> {
    // See `live_selection_operations`: a small fixture avoids depending on the
    // demo document's oversized preview frame on macOS.
    let workspace = Workspace::new()?;
    let doc = workspace.fixture("input.ptz")?;
    let app = launch_live_with_open("viewport", Some("write"), false, true, Some(&doc))?;
    // Snapshot assertions need an accessibility tree. Bridge checks run on
    // every platform, including the headless Linux and macOS runners.
    let a11y = live_a11y_ready(&app.handshake)?;
    let req = |method: &str, params: Value| -> Result<Value, Box<dyn Error>> {
        live_request(
            &app.handshake,
            raw_body(&app.handshake, method, params),
            live_deadline(),
        )
    };
    let state = || req("state", json!({}));
    let version = state()?["result"]["document_version"]
        .as_u64()
        .ok_or("version missing")?;

    if let Some(before) = optional_ui_snapshot(&app.handshake, a11y)? {
        for name in ["viewport_state", "set_zoom", "fit_to_screen"] {
            assert!(
                before["result"]["available_commands"]
                    .as_array()
                    .is_some_and(|list| list.iter().any(|entry| entry == name))
            );
        }
    }

    let initial = req("viewport_state", json!({}))?;
    assert_eq!(initial["ok"], true);
    let zoom_before = initial["result"]["camera"]["zoom"]
        .as_f64()
        .ok_or("camera zoom missing")?;
    assert!(zoom_before.is_finite());

    let zoom_params = |zoom: f64| json!({"zoom": zoom, "expected_version": version});
    let fit_params = || json!({"expected_version": version});
    let changed = req("set_zoom", zoom_params(1.25))?;
    assert_eq!(changed["ok"], true, "{changed}");
    assert_eq!(changed["result"]["changed"], true);
    assert_eq!(changed["result"]["document_version"], version);
    let zoom_after = req("viewport_state", json!({}))?["result"]["camera"]["zoom"]
        .as_f64()
        .ok_or("camera zoom missing")?;
    // The small fixture can start at the zoom ceiling, so compare with the
    // requested value instead of assuming the camera started further out.
    assert!((zoom_after - 1.25).abs() < 1e-6, "{zoom_after}");

    let repeat = req("set_zoom", zoom_params(1.25))?;
    assert_eq!(repeat["result"]["changed"], false);
    assert_eq!(repeat["result"]["document_version"], version);

    let bad = req("set_zoom", zoom_params(f64::NAN))?;
    assert_eq!(bad["error"]["code"], "invalid_input");
    let clamped = req("set_zoom", zoom_params(999.0))?;
    assert_eq!(clamped["result"]["changed"], true);
    let clamped_zoom = req("viewport_state", json!({}))?["result"]["camera"]["zoom"]
        .as_f64()
        .ok_or("camera zoom missing")?;
    assert!(clamped_zoom <= 4.0);

    let fit = req("fit_to_screen", fit_params())?;
    assert_eq!(fit["ok"], true, "{fit}");
    assert_eq!(fit["result"]["document_version"], version);
    let fit_repeat = req("fit_to_screen", fit_params())?;
    assert_eq!(fit_repeat["result"]["changed"], false);

    assert_eq!(state()?["result"]["document_version"], version);
    assert!(state()?["result"]["viewport"].is_object());

    let mut wrong_session = raw_body(&app.handshake, "viewport_state", json!({}));
    wrong_session["session_id"] = json!("other");
    assert_eq!(
        live_request(&app.handshake, wrong_session, live_deadline())?["error"]["code"],
        "session_unknown"
    );
    let mut wrong_token = raw_body(&app.handshake, "viewport_state", json!({}));
    wrong_token["token"] = json!("wrong");
    assert_eq!(
        live_request(&app.handshake, wrong_token, live_deadline())?["error"]["code"],
        "token_rejected"
    );
    drop(app);

    let no_consent = launch_live_inner("viewport-noconsent", None, false, true)?;
    let denied = live_request(
        &no_consent.handshake,
        raw_body(&no_consent.handshake, "viewport_state", json!({})),
        live_deadline(),
    )?;
    assert_eq!(denied["error"]["code"], "consent_required");
    drop(no_consent);
    Ok(())
}

#[test]
fn live_layer_metadata_operations() -> Result<(), Box<dyn Error>> {
    let workspace = Workspace::new()?;
    let input = workspace.fixture("input.ptz")?;
    let multi = workspace.path("multi.ptz");
    agent(&workspace)?.run(Operation::AddLayer {
        path: input,
        layer_id: "extra".into(),
        name: "Extra".into(),
        width: 2.0,
        height: 1.0,
        output: multi.clone(),
    })?;
    let app = launch_live_with_open("metadata", Some("write"), false, true, Some(&multi))?;
    // Snapshot assertions need an accessibility tree. Bridge checks run on
    // every platform, including the headless Linux and macOS runners.
    let a11y = live_a11y_ready(&app.handshake)?;
    let req = |method: &str, params: Value| -> Result<Value, Box<dyn Error>> {
        live_request(
            &app.handshake,
            raw_body(&app.handshake, method, params),
            live_deadline(),
        )
    };
    let state = || req("state", json!({}));
    let initial = state()?;
    assert_eq!(initial["ok"], true);
    assert_eq!(
        initial["result"]["layers"].as_array().map(Vec::len),
        Some(2)
    );
    let mut version = initial["result"]["document_version"]
        .as_u64()
        .ok_or("version missing")?;

    let names = [
        "set_layer_opacity",
        "rename_layer",
        "set_layer_locked",
        "set_layer_blend_mode",
        "reorder_layer",
    ];
    if let Some(before) = optional_ui_snapshot(&app.handshake, a11y)? {
        for name in names {
            assert!(
                before["result"]["available_commands"]
                    .as_array()
                    .is_some_and(|list| list.iter().any(|entry| entry == name))
            );
        }
    }

    let mut mutate = |method: &str, params: Value| -> Result<Value, Box<dyn Error>> {
        let mut params = params;
        params["expected_version"] = json!(version);
        let result = req(method, params)?;
        assert_eq!(result["ok"], true, "{method}: {result}");
        assert_eq!(result["result"]["changed"], true, "{method}");
        version = result["result"]["document_version"]
            .as_u64()
            .ok_or("version missing")?;
        Ok(result)
    };

    mutate(
        "set_layer_opacity",
        json!({"layer_id": "raster-1", "opacity": 0.25}),
    )?;
    assert_eq!(
        live_layer(&state()?, "raster-1")?["opacity"].as_f64(),
        Some(0.25)
    );
    mutate(
        "rename_layer",
        json!({"layer_id": "extra", "name": "Renamed"}),
    )?;
    assert_eq!(live_layer(&state()?, "extra")?["name"], "Renamed");
    mutate(
        "set_layer_locked",
        json!({"layer_id": "extra", "locked": true}),
    )?;
    assert_eq!(live_layer(&state()?, "extra")?["locked"], true);
    mutate(
        "set_layer_blend_mode",
        json!({"layer_id": "raster-1", "mode": "multiply"}),
    )?;
    assert_eq!(live_layer(&state()?, "raster-1")?["blend_mode"], "multiply");
    mutate("reorder_layer", json!({"layer_id": "raster-1", "to": 0}))?;
    assert_eq!(state()?["result"]["layers"][0]["layer_id"], "raster-1");

    let repeat = req(
        "set_layer_opacity",
        json!({"layer_id": "raster-1", "opacity": 0.25, "expected_version": version}),
    )?;
    assert_eq!(repeat["ok"], true);
    assert_eq!(repeat["result"]["changed"], false);
    assert_eq!(repeat["result"]["document_version"], version);

    let conflict = req(
        "rename_layer",
        json!({"layer_id": "extra", "name": "Other", "expected_version": version - 1}),
    )?;
    assert_eq!(conflict["error"]["code"], "version_conflict");
    let unknown = req(
        "set_layer_locked",
        json!({"layer_id": "missing", "locked": true, "expected_version": version}),
    )?;
    assert_eq!(unknown["error"]["code"], "unknown_layer");
    let invalid = req(
        "set_layer_opacity",
        json!({"layer_id": "raster-1", "opacity": 2.0, "expected_version": version}),
    )?;
    assert_eq!(invalid["error"]["code"], "invalid_input");

    if let Some(after) = optional_ui_snapshot(&app.handshake, a11y)? {
        for name in names {
            assert!(
                after["result"]["available_commands"]
                    .as_array()
                    .is_some_and(|list| list.iter().any(|entry| entry == name))
            );
        }
    }

    let mut wrong_session = raw_body(&app.handshake, "state", json!({}));
    wrong_session["session_id"] = json!("other-session");
    let result = live_request(&app.handshake, wrong_session, live_deadline())?;
    assert_eq!(result["error"]["code"], "session_unknown");
    let mut wrong_token = raw_body(&app.handshake, "state", json!({}));
    wrong_token["token"] = json!("wrong-token");
    let result = live_request(&app.handshake, wrong_token, live_deadline())?;
    assert_eq!(result["error"]["code"], "token_rejected");
    drop(app);

    let read_only =
        launch_live_with_open("metadata-read", Some("read"), false, true, Some(&multi))?;
    let denied = live_request(
        &read_only.handshake,
        raw_body(
            &read_only.handshake,
            "set_layer_opacity",
            json!({"layer_id": "raster-1", "opacity": 0.5, "expected_version": 0}),
        ),
        live_deadline(),
    )?;
    assert_eq!(denied["error"]["code"], "consent_required");
    // Red: a fresh editor's first snapshot could be read before its tree was
    // ready, so the unavailable list was empty for the wrong reason. Green:
    // wait on this instance with the bounded helper before the snapshot. The
    // consent refusal above stays independent of tree readiness.
    if live_a11y_ready(&read_only.handshake)? {
        let snapshot = live_request(
            &read_only.handshake,
            raw_body(&read_only.handshake, "ui-snapshot", json!({})),
            live_deadline(),
        )?;
        for name in names {
            assert!(
                snapshot["result"]["unavailable_commands"]
                    .as_array()
                    .is_some_and(|list| list.iter().any(|entry| {
                        entry["name"] == name && entry["reason"] == "Write consent was not granted"
                    }))
            );
        }
    }
    drop(read_only);
    Ok(())
}

#[test]
fn live_selection_operations() -> Result<(), Box<dyn Error>> {
    // These tests read `state` to get the version, and the demo document's
    // preview frame is large enough to be cut on macOS. A small fixture keeps
    // the bridge checks running there without depending on that frame.
    let workspace = Workspace::new()?;
    let doc = workspace.fixture("input.ptz")?;
    let app = launch_live_with_open("selection", Some("write"), false, true, Some(&doc))?;
    // Snapshot assertions need an accessibility tree. Bridge checks run on
    // every platform, including the headless Linux and macOS runners.
    let a11y = live_a11y_ready(&app.handshake)?;
    let req = |method: &str, params: Value| -> Result<Value, Box<dyn Error>> {
        live_request(
            &app.handshake,
            raw_body(&app.handshake, method, params),
            live_deadline(),
        )
    };
    let state = || req("state", json!({}));
    let mut version = state()?["result"]["document_version"]
        .as_u64()
        .ok_or("version missing")?;

    let names = [
        "select_all",
        "clear_selection",
        "set_selection",
        "invert_selection",
    ];
    if let Some(before) = optional_ui_snapshot(&app.handshake, a11y)? {
        for name in names {
            assert!(
                before["result"]["available_commands"]
                    .as_array()
                    .is_some_and(|list| list.iter().any(|entry| entry == name))
            );
        }
    }

    version = live_mutate(&app.handshake, "select_all", json!({}), version)?.1;
    let all = state()?;
    assert!(all["result"]["selection"].is_object());
    let repeat_all = req("select_all", json!({"expected_version": version}))?;
    assert_eq!(repeat_all["result"]["changed"], false);
    assert_eq!(repeat_all["result"]["document_version"], version);

    version = live_mutate(
        &app.handshake,
        "set_selection",
        json!({"x": 0.0, "y": 0.0, "width": 1.0, "height": 1.0, "angle": 0.0}),
        version,
    )?
    .1;
    let set = state()?;
    assert_eq!(set["result"]["selection"]["width"], 1.0);
    let repeat_set = req(
        "set_selection",
        json!({"x": 0.0, "y": 0.0, "width": 1.0, "height": 1.0, "angle": 0.0, "expected_version": version}),
    )?;
    assert_eq!(repeat_set["result"]["changed"], false);
    assert_eq!(repeat_set["result"]["document_version"], version);

    version = live_mutate(&app.handshake, "clear_selection", json!({}), version)?.1;
    assert!(state()?["result"]["selection"].is_null());
    let repeat_clear = req("clear_selection", json!({"expected_version": version}))?;
    assert_eq!(repeat_clear["result"]["changed"], false);
    assert_eq!(repeat_clear["result"]["document_version"], version);

    version = live_mutate(
        &app.handshake,
        "set_selection",
        json!({"x": 0.0, "y": 0.0, "width": 1.0, "height": 1.0, "angle": 0.0}),
        version,
    )?
    .1;
    version = live_mutate(&app.handshake, "invert_selection", json!({}), version)?.1;
    assert_eq!(state()?["result"]["selection"]["inverted"], true);

    let conflict = req("select_all", json!({"expected_version": version - 1}))?;
    assert_eq!(conflict["error"]["code"], "version_conflict");
    let invalid = req(
        "set_selection",
        json!({"x": 0.0, "y": 0.0, "width": -1.0, "height": 1.0, "angle": 0.0, "expected_version": version}),
    )?;
    assert_eq!(invalid["error"]["code"], "invalid_input");

    if let Some(after) = optional_ui_snapshot(&app.handshake, a11y)? {
        for name in names {
            assert!(
                after["result"]["available_commands"]
                    .as_array()
                    .is_some_and(|list| list.iter().any(|entry| entry == name))
            );
        }
    }

    let mut wrong_session = raw_body(&app.handshake, "state", json!({}));
    wrong_session["session_id"] = json!("other");
    assert_eq!(
        live_request(&app.handshake, wrong_session, live_deadline())?["error"]["code"],
        "session_unknown"
    );
    let mut wrong_token = raw_body(&app.handshake, "state", json!({}));
    wrong_token["token"] = json!("wrong");
    assert_eq!(
        live_request(&app.handshake, wrong_token, live_deadline())?["error"]["code"],
        "token_rejected"
    );
    drop(app);

    let read_only = launch_live_inner("selection-read", Some("read"), false, true)?;
    let denied = live_request(
        &read_only.handshake,
        raw_body(
            &read_only.handshake,
            "select_all",
            json!({"expected_version": 0}),
        ),
        live_deadline(),
    )?;
    assert_eq!(denied["error"]["code"], "consent_required");
    // Red: a fresh editor's first snapshot could be read before its tree was
    // ready, so the unavailable list was empty for the wrong reason. Green:
    // wait on this instance with the bounded helper before the snapshot. The
    // consent refusal above stays independent of tree readiness.
    if live_a11y_ready(&read_only.handshake)? {
        let snapshot = live_request(
            &read_only.handshake,
            raw_body(&read_only.handshake, "ui-snapshot", json!({})),
            live_deadline(),
        )?;
        for name in [
            "select_all",
            "clear_selection",
            "set_selection",
            "invert_selection",
        ] {
            assert!(
                snapshot["result"]["unavailable_commands"]
                    .as_array()
                    .is_some_and(|list| list.iter().any(|entry| {
                        entry["name"] == name && entry["reason"] == "Write consent was not granted"
                    }))
            );
        }
    }
    drop(read_only);
    Ok(())
}

#[test]
fn live_transform_layer_operation() -> Result<(), Box<dyn Error>> {
    let workspace = Workspace::new()?;
    let doc = workspace.fixture("input.ptz")?;
    let app = launch_live_with_open("transform", Some("write"), false, true, Some(&doc))?;
    // Snapshot assertions need an accessibility tree. Bridge checks run on
    // every platform, including the headless Linux and macOS runners.
    let a11y = live_a11y_ready(&app.handshake)?;
    let req = |method: &str, params: Value| -> Result<Value, Box<dyn Error>> {
        live_request(
            &app.handshake,
            raw_body(&app.handshake, method, params),
            live_deadline(),
        )
    };
    let state = || req("state", json!({}));
    let mut version = state()?["result"]["document_version"]
        .as_u64()
        .ok_or("version missing")?;

    if let Some(before) = optional_ui_snapshot(&app.handshake, a11y)? {
        assert!(
            before["result"]["available_commands"]
                .as_array()
                .is_some_and(|list| list.iter().any(|entry| entry == "transform_layer"))
        );
    }

    let tx = json!({
        "layer_id": "raster-1",
        "x": 3.0,
        "y": 4.0,
        "scale_x": 1.5,
        "scale_y": 2.0,
        "rotation": 0.25,
        "flip_h": true,
        "flip_v": false,
    });
    let mut params = tx.clone();
    params["expected_version"] = json!(version);
    let result = req("transform_layer", params)?;
    assert_eq!(result["ok"], true, "{result}");
    assert_eq!(result["result"]["changed"], true);
    version = result["result"]["document_version"]
        .as_u64()
        .ok_or("version missing")?;
    let layers = state()?;
    let transform = live_layer(&layers, "raster-1")?["transform"].clone();
    assert_eq!(transform["x"], 3.0);
    assert_eq!(transform["scaleX"], 1.5);
    assert_eq!(transform["flipH"], true);

    let mut repeat = tx.clone();
    repeat["expected_version"] = json!(version);
    let repeat = req("transform_layer", repeat)?;
    assert_eq!(repeat["ok"], true);
    assert_eq!(repeat["result"]["changed"], false);
    assert_eq!(repeat["result"]["document_version"], version);

    let mut conflict = tx.clone();
    conflict["expected_version"] = json!(version - 1);
    assert_eq!(
        req("transform_layer", conflict)?["error"]["code"],
        "version_conflict"
    );
    let mut bad_scale = tx.clone();
    bad_scale["scale_x"] = json!(0.0);
    bad_scale["expected_version"] = json!(version);
    assert_eq!(
        req("transform_layer", bad_scale)?["error"]["code"],
        "invalid_input"
    );
    let mut unknown = tx.clone();
    unknown["layer_id"] = json!("missing");
    unknown["expected_version"] = json!(version);
    assert_eq!(
        req("transform_layer", unknown)?["error"]["code"],
        "unknown_layer"
    );

    if let Some(after) = optional_ui_snapshot(&app.handshake, a11y)? {
        assert!(
            after["result"]["available_commands"]
                .as_array()
                .is_some_and(|list| list.iter().any(|entry| entry == "transform_layer"))
        );
    }

    let mut wrong_session = raw_body(&app.handshake, "state", json!({}));
    wrong_session["session_id"] = json!("other");
    assert_eq!(
        live_request(&app.handshake, wrong_session, live_deadline())?["error"]["code"],
        "session_unknown"
    );
    let mut wrong_token = raw_body(&app.handshake, "state", json!({}));
    wrong_token["token"] = json!("wrong");
    assert_eq!(
        live_request(&app.handshake, wrong_token, live_deadline())?["error"]["code"],
        "token_rejected"
    );
    drop(app);
    std::thread::sleep(std::time::Duration::from_millis(500));

    let read_only = launch_live_inner("transform-read", Some("read"), false, true)?;
    let mut denied = tx.clone();
    denied["expected_version"] = json!(0);
    assert_eq!(
        live_request(
            &read_only.handshake,
            raw_body(&read_only.handshake, "transform_layer", denied),
            live_deadline()
        )?["error"]["code"],
        "consent_required"
    );
    // Red: a fresh editor's first snapshot could be read before its tree was
    // ready, so the unavailable list was empty for the wrong reason. Green:
    // wait on this instance with the bounded helper before the snapshot. The
    // consent refusal above stays independent of tree readiness.
    if live_a11y_ready(&read_only.handshake)? {
        let snapshot = live_request(
            &read_only.handshake,
            raw_body(&read_only.handshake, "ui-snapshot", json!({})),
            live_deadline(),
        )?;
        assert!(
            snapshot["result"]["unavailable_commands"]
                .as_array()
                .is_some_and(|list| list.iter().any(|entry| {
                    entry["name"] == "transform_layer"
                        && entry["reason"] == "Write consent was not granted"
                }))
        );
    }
    drop(read_only);
    Ok(())
}

#[test]
fn live_adjustment_and_rasterize_operations() -> Result<(), Box<dyn Error>> {
    let workspace = Workspace::new()?;
    let doc = workspace.path("shape.ptz");
    shape_document(&doc)?;
    let app = launch_live_with_open("baking", Some("write"), false, true, Some(&doc))?;
    // Snapshot assertions need an accessibility tree. Bridge checks run on
    // every platform, including the headless Linux and macOS runners.
    let a11y = live_a11y_ready(&app.handshake)?;
    let req = |method: &str, params: Value| -> Result<Value, Box<dyn Error>> {
        live_request(
            &app.handshake,
            raw_body(&app.handshake, method, params),
            live_deadline(),
        )
    };
    let state = || req("state", json!({}));
    let mut version = state()?["result"]["document_version"]
        .as_u64()
        .ok_or("version missing")?;
    assert_eq!(live_layer(&state()?, "shape-1")?["layer_type"], "shape");

    if let Some(before) = optional_ui_snapshot(&app.handshake, a11y)? {
        for name in [
            "set_layer_adjustment",
            "clear_layer_adjustment",
            "rasterize_layer",
        ] {
            assert!(
                before["result"]["available_commands"]
                    .as_array()
                    .is_some_and(|list| list.iter().any(|entry| entry == name))
            );
        }
    }

    let adjust =
        json!({"layer_id": "shape-1", "brightness": 0.2, "contrast": 0.1, "saturation": 0.0});
    let mut params = adjust.clone();
    params["expected_version"] = json!(version);
    let result = req("set_layer_adjustment", params)?;
    assert_eq!(result["ok"], true, "{result}");
    assert_eq!(result["result"]["changed"], true);
    version = result["result"]["document_version"]
        .as_u64()
        .ok_or("version missing")?;
    let adjusted_state = state()?;
    let layer = live_layer(&adjusted_state, "shape-1")?;
    assert_eq!(layer["has_adjustments"], true);
    assert_eq!(layer["basic_adjustment"]["brightness"], 0.2);

    let mut repeat = adjust.clone();
    repeat["expected_version"] = json!(version);
    let repeat = req("set_layer_adjustment", repeat)?;
    assert_eq!(repeat["result"]["changed"], false);
    assert_eq!(repeat["result"]["document_version"], version);

    let mut bad = adjust.clone();
    bad["brightness"] = json!(f64::NAN);
    bad["expected_version"] = json!(version);
    assert_eq!(
        req("set_layer_adjustment", bad)?["error"]["code"],
        "invalid_input"
    );

    let mut clear = json!({"layer_id": "shape-1"});
    clear["expected_version"] = json!(version);
    let result = req("clear_layer_adjustment", clear)?;
    assert_eq!(result["result"]["changed"], true);
    version = result["result"]["document_version"]
        .as_u64()
        .ok_or("version missing")?;
    assert!(live_layer(&state()?, "shape-1")?["basic_adjustment"].is_null());
    let mut clear_repeat = json!({"layer_id": "shape-1"});
    clear_repeat["expected_version"] = json!(version);
    assert_eq!(
        req("clear_layer_adjustment", clear_repeat)?["result"]["changed"],
        false
    );

    let mut raster = json!({"layer_id": "shape-1"});
    raster["expected_version"] = json!(version);
    let result = req("rasterize_layer", raster)?;
    assert_eq!(result["ok"], true, "{result}");
    assert_eq!(result["result"]["changed"], true);
    version = result["result"]["document_version"]
        .as_u64()
        .ok_or("version missing")?;
    assert_eq!(live_layer(&state()?, "shape-1")?["layer_type"], "raster");
    let mut raster_repeat = json!({"layer_id": "shape-1"});
    raster_repeat["expected_version"] = json!(version);
    assert_eq!(
        req("rasterize_layer", raster_repeat)?["result"]["changed"],
        false
    );

    let mut conflict = json!({"layer_id": "shape-1"});
    conflict["expected_version"] = json!(version - 1);
    assert_eq!(
        req("clear_layer_adjustment", conflict)?["error"]["code"],
        "version_conflict"
    );
    let mut unknown = json!({"layer_id": "missing"});
    unknown["expected_version"] = json!(version);
    assert_eq!(
        req("clear_layer_adjustment", unknown)?["error"]["code"],
        "unknown_layer"
    );

    if let Some(after) = optional_ui_snapshot(&app.handshake, a11y)? {
        for name in ["set_layer_adjustment", "clear_layer_adjustment"] {
            assert!(
                after["result"]["available_commands"]
                    .as_array()
                    .is_some_and(|list| list.iter().any(|entry| entry == name))
            );
        }
        // `shape-1` is a raster layer now, so the snapshot must stop advertising
        // rasterize instead of promising a request that reports no change.
        assert!(
            after["result"]["unavailable_commands"]
                .as_array()
                .is_some_and(|list| list.iter().any(|entry| entry["name"] == "rasterize_layer")),
            "rasterize_layer must be unavailable for the rasterized layer: {after}"
        );
    }

    let mut wrong_session = raw_body(&app.handshake, "state", json!({}));
    wrong_session["session_id"] = json!("other");
    assert_eq!(
        live_request(&app.handshake, wrong_session, live_deadline())?["error"]["code"],
        "session_unknown"
    );
    let mut wrong_token = raw_body(&app.handshake, "state", json!({}));
    wrong_token["token"] = json!("wrong");
    assert_eq!(
        live_request(&app.handshake, wrong_token, live_deadline())?["error"]["code"],
        "token_rejected"
    );
    drop(app);
    std::thread::sleep(std::time::Duration::from_millis(500));

    let read_only = launch_live_with_open("baking-read", Some("read"), false, true, Some(&doc))?;
    let mut denied = json!({"layer_id": "shape-1"});
    denied["expected_version"] = json!(0);
    assert_eq!(
        live_request(
            &read_only.handshake,
            raw_body(&read_only.handshake, "rasterize_layer", denied),
            live_deadline()
        )?["error"]["code"],
        "consent_required"
    );
    // Red: a fresh editor's first snapshot could be read before its tree was
    // ready, so the unavailable list was empty for the wrong reason. Green:
    // wait on this instance with the bounded helper before the snapshot. The
    // consent refusal above stays independent of tree readiness.
    if live_a11y_ready(&read_only.handshake)? {
        let snapshot = live_request(
            &read_only.handshake,
            raw_body(&read_only.handshake, "ui-snapshot", json!({})),
            live_deadline(),
        )?;
        for name in [
            "set_layer_adjustment",
            "clear_layer_adjustment",
            "rasterize_layer",
        ] {
            assert!(
                snapshot["result"]["unavailable_commands"]
                    .as_array()
                    .is_some_and(|list| list.iter().any(|entry| {
                        entry["name"] == name && entry["reason"] == "Write consent was not granted"
                    }))
            );
        }
    }
    drop(read_only);
    Ok(())
}

#[test]
fn live_canvas_operations() -> Result<(), Box<dyn Error>> {
    let workspace = Workspace::new()?;
    let doc = workspace.fixture("canvas.ptz")?;
    let app = launch_live_with_open("canvas", Some("write"), false, true, Some(&doc))?;
    // Snapshot assertions need an accessibility tree. Bridge checks run on
    // every platform, including the headless Linux and macOS runners.
    let a11y = live_a11y_ready(&app.handshake)?;
    let req = |method: &str, params: Value| -> Result<Value, Box<dyn Error>> {
        live_request(
            &app.handshake,
            raw_body(&app.handshake, method, params),
            live_deadline(),
        )
    };
    let state = || req("state", json!({}));
    let mut version = state()?["result"]["document_version"]
        .as_u64()
        .ok_or("version missing")?;
    assert_eq!(state()?["result"]["dimensions"]["width"], 2.0);

    if let Some(before) = optional_ui_snapshot(&app.handshake, a11y)? {
        for name in ["resize_canvas", "crop_canvas", "apply_crop"] {
            assert!(
                before["result"]["available_commands"]
                    .as_array()
                    .is_some_and(|list| list.iter().any(|entry| entry == name))
            );
        }
    }

    let mut resize = json!({"width": 6.0, "height": 3.0});
    resize["expected_version"] = json!(version);
    let result = req("resize_canvas", resize)?;
    assert_eq!(result["ok"], true, "{result}");
    assert_eq!(result["result"]["changed"], true);
    version = result["result"]["document_version"]
        .as_u64()
        .ok_or("version missing")?;
    assert_eq!(state()?["result"]["dimensions"]["width"], 6.0);
    let mut resize_repeat = json!({"width": 6.0, "height": 3.0});
    resize_repeat["expected_version"] = json!(version);
    let repeat = req("resize_canvas", resize_repeat)?;
    assert_eq!(repeat["result"]["changed"], false);
    assert_eq!(repeat["result"]["document_version"], version);

    let before_crop = state()?;
    let layer_x_before = live_layer(&before_crop, "raster-1")?["transform"]["x"]
        .as_f64()
        .ok_or("layer x missing")?;

    let mut crop = json!({"x": 1.0, "y": 0.0, "width": 4.0, "height": 2.0});
    crop["expected_version"] = json!(version);
    let result = req("crop_canvas", crop)?;
    assert_eq!(result["ok"], true, "{result}");
    assert_eq!(result["result"]["changed"], true);
    version = result["result"]["document_version"]
        .as_u64()
        .ok_or("version missing")?;
    let after_crop = state()?;
    assert_eq!(after_crop["result"]["dimensions"]["width"], 4.0);
    let layer_x_after = live_layer(&after_crop, "raster-1")?["transform"]["x"]
        .as_f64()
        .ok_or("layer x missing")?;
    assert_eq!(layer_x_after, layer_x_before - 1.0);

    let render_before = after_crop["result"]["render_bytes"]
        .as_array()
        .ok_or("render bytes missing")?
        .clone();
    assert!(!render_before.is_empty());
    let mut apply = json!({"x": 0.0, "y": 0.0, "width": 2.0, "height": 1.0});
    apply["expected_version"] = json!(version);
    let result = req("apply_crop", apply)?;
    assert_eq!(result["ok"], true, "{result}");
    assert_eq!(result["result"]["changed"], true);
    version = result["result"]["document_version"]
        .as_u64()
        .ok_or("version missing")?;
    let dims = state()?;
    assert_eq!(dims["result"]["dimensions"]["width"], 2.0);
    assert_eq!(dims["result"]["dimensions"]["height"], 1.0);
    let render_after = dims["result"]["render_bytes"]
        .as_array()
        .ok_or("render bytes missing")?;
    assert!(!render_after.is_empty());
    assert_ne!(render_after, &render_before);
    let mut apply_repeat = json!({"x": 0.0, "y": 0.0, "width": 2.0, "height": 1.0});
    apply_repeat["expected_version"] = json!(version);
    let repeated = req("apply_crop", apply_repeat)?;
    assert_eq!(
        repeated["result"]["changed"], true,
        "core owns crop idempotency"
    );
    assert!(
        repeated["result"]["document_version"].as_u64().is_some(),
        "a repeated crop reports the new version"
    );

    // The documented workflow reads state after an edit, so refresh the
    // version before the next write instead of reusing the reply's.
    let refreshed = state()?;
    version = refreshed["result"]["document_version"]
        .as_u64()
        .ok_or("version missing after state refresh")?;
    let mut bad = json!({"width": 0.0, "height": 3.0});
    bad["expected_version"] = json!(version);
    assert_eq!(req("resize_canvas", bad)?["error"]["code"], "invalid_input");
    let mut conflict = json!({"width": 8.0, "height": 8.0});
    conflict["expected_version"] = json!(version - 1);
    assert_eq!(
        req("resize_canvas", conflict)?["error"]["code"],
        "version_conflict"
    );

    if let Some(after) = optional_ui_snapshot(&app.handshake, a11y)? {
        for name in ["resize_canvas", "crop_canvas", "apply_crop"] {
            assert!(
                after["result"]["available_commands"]
                    .as_array()
                    .is_some_and(|list| list.iter().any(|entry| entry == name))
            );
        }
    }

    let mut wrong_session = raw_body(&app.handshake, "state", json!({}));
    wrong_session["session_id"] = json!("other");
    assert_eq!(
        live_request(&app.handshake, wrong_session, live_deadline())?["error"]["code"],
        "session_unknown"
    );
    let mut wrong_token = raw_body(&app.handshake, "state", json!({}));
    wrong_token["token"] = json!("wrong");
    assert_eq!(
        live_request(&app.handshake, wrong_token, live_deadline())?["error"]["code"],
        "token_rejected"
    );
    drop(app);
    std::thread::sleep(std::time::Duration::from_millis(500));

    let read_only = launch_live_with_open("canvas-read", Some("read"), false, true, Some(&doc))?;
    let mut denied = json!({"width": 4.0, "height": 4.0});
    denied["expected_version"] = json!(0);
    assert_eq!(
        live_request(
            &read_only.handshake,
            raw_body(&read_only.handshake, "resize_canvas", denied),
            live_deadline()
        )?["error"]["code"],
        "consent_required"
    );
    // Red: this editor could publish its handshake before the first tree was
    // captured, so the snapshot answered ui_unavailable. Green: wait for a
    // usable tree before asserting the catalog; consent refusal stays checked
    // even where no tree is available.
    if live_a11y_ready(&read_only.handshake)? {
        let snapshot = live_request(
            &read_only.handshake,
            raw_body(&read_only.handshake, "ui-snapshot", json!({})),
            live_deadline(),
        )?;
        for name in ["resize_canvas", "crop_canvas", "apply_crop"] {
            assert!(
                snapshot["result"]["unavailable_commands"]
                    .as_array()
                    .is_some_and(|list| list.iter().any(|entry| {
                        entry["name"] == name && entry["reason"] == "Write consent was not granted"
                    }))
            );
        }
    }
    drop(read_only);
    Ok(())
}

fn mcp_call(
    binary: &str,
    read_root: &std::path::Path,
    handshake: &std::path::Path,
    method: &str,
    params: Value,
) -> Result<Value, Box<dyn Error>> {
    let read_root_arg = read_root.to_string_lossy().into_owned();
    let handshake_arg = handshake.to_string_lossy().into_owned();
    let mut child = ReapChild(
        Command::new(binary)
            .args(["mcp", "--read-root", &read_root_arg])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?,
    );
    let mut params = params;
    if is_live_write(method) {
        let key = handshake.to_string_lossy();
        if params.get("document_id").is_none()
            && let Some(id) = remembered_document_id(&key)
        {
            params["document_id"] = json!(id);
        }
        if params.get("session_generation").is_none()
            && let Some(generation) = remembered_generation(&key)
        {
            params["session_generation"] = json!(generation);
        }
    }
    let arguments = json!({
        "handshake": handshake_arg,
        "method": method,
        "params": params,
    });
    let mut stdin = child
        .stdin
        .take()
        .ok_or_else(|| std::io::Error::other("MCP stdin is not piped"))?;
    writeln!(
        stdin,
        "{}",
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2026-07-28","capabilities":{},"clientInfo":{"name":"test","version":"0"}}})
    )?;
    writeln!(
        stdin,
        "{}",
        json!({"jsonrpc":"2.0","method":"notifications/initialized"})
    )?;
    writeln!(
        stdin,
        "{}",
        json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"live_call","arguments":arguments}})
    )?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| std::io::Error::other("MCP stdout is not piped"))?;
    let lines = spawn_response_reader(stdout);
    let response = await_reply(&lines, &mut child, 2, MCP_RESPONSE_TIMEOUT)?;
    if method == "state"
        && let Some(text) = response["result"]["content"][0]["text"].as_str()
        && let Ok(inner) = serde_json::from_str::<Value>(text)
    {
        let key = handshake.to_string_lossy();
        remember_document_id(&key, &inner);
    }
    Ok(response)
}

#[test]
fn mcp_live_call_exposes_the_editor_bridge() -> Result<(), Box<dyn Error>> {
    let workspace = Workspace::new()?;
    // See `live_selection_operations`: the live `state` reply for the demo
    // document is large enough to be cut on macOS.
    let doc = workspace.fixture("input.ptz")?;
    let app = launch_live_with_open("mcp-live", Some("write"), false, true, Some(&doc))?;
    // The MCP live_call path does not need an accessibility tree. Only the
    // ui-snapshot assertion is gated, so the handshake read-root check still
    // runs on the headless Linux and macOS runners.
    let a11y = live_a11y_ready(&app.handshake)?;
    let binary = env!("CARGO_BIN_EXE_photrez-agent");
    // The launcher's workspace root is already resolved. Use the handshake path
    // it exposes instead of rebuilding a path from the process id.
    let handshake = app.handshake_path.clone();
    let read_root = handshake
        .parent()
        .ok_or("handshake has no parent directory")?;

    let state = mcp_call(binary, read_root, &handshake, "state", json!({}))?;
    assert_eq!(state["result"]["isError"], false, "{state}");
    let state_text = state["result"]["content"][0]["text"]
        .as_str()
        .ok_or("state text missing")?;
    let state_value: Value = serde_json::from_str(state_text)?;
    assert_eq!(state_value["ok"], true);
    let version = state_value["result"]["document_version"]
        .as_u64()
        .ok_or("version missing")?;

    let snapshot = mcp_call(binary, read_root, &handshake, "ui-snapshot", json!({}))?;
    if a11y {
        assert_eq!(snapshot["result"]["isError"], false);
    }

    let changed = mcp_call(
        binary,
        read_root,
        &handshake,
        "select_all",
        json!({"expected_version": version}),
    )?;
    assert_eq!(changed["result"]["isError"], false);
    let changed_text = changed["result"]["content"][0]["text"]
        .as_str()
        .ok_or("changed text missing")?;
    assert_eq!(
        serde_json::from_str::<Value>(changed_text)?["result"]["changed"],
        true
    );
    let mut rejected_handshake: Value = serde_json::from_str(&fs::read_to_string(&handshake)?)?;
    rejected_handshake["token"] = json!("wrong-token");
    let outside_path = workspace.path("rejected-handshake.json");
    fs::write(&outside_path, rejected_handshake.to_string())?;
    let rejected = mcp_call(binary, read_root, &outside_path, "state", json!({}))?;
    assert_eq!(rejected["error"]["code"], -32602);
    let message = rejected["error"]["message"]
        .as_str()
        .ok_or("rejection message missing")?;
    assert!(
        message.contains("handshake path is outside the configured read roots"),
        "{message}"
    );

    let inside_path = read_root.join("rejected-handshake.json");
    fs::write(&inside_path, rejected_handshake.to_string())?;
    // A wrong token cannot answer the identity challenge, so the client
    // refuses locally before sending state parameters to the loopback peer.
    let rejected = mcp_call(binary, read_root, &inside_path, "state", json!({}))?;
    assert_eq!(rejected["error"]["code"], -32602, "{rejected}");
    let message = rejected["error"]["message"]
        .as_str()
        .ok_or("rejection message missing")?;
    assert!(message.contains("did not prove"), "{message}");
    drop(app);

    // Red: the missing handshake lived outside the read root, so the test
    // passed on outside-root rejection instead of a missing file. Green: the
    // uncreated path sits under the workspace read root passed to mcp_call.
    let missing_path = workspace.path("missing-handshake.json");
    assert!(!missing_path.exists());
    let missing = mcp_call(binary, &workspace.root, &missing_path, "state", json!({}))?;
    assert_eq!(missing["error"]["code"], -32602);
    let missing_message = missing["error"]["message"]
        .as_str()
        .ok_or("missing handshake message missing")?;
    assert!(
        missing_message.contains("cannot read handshake file"),
        "the in-root path must reach the handshake read, not authorization: {missing_message}"
    );
    Ok(())
}

#[test]
fn mcp_timed_out_write_reports_an_unknown_outcome() -> Result<(), Box<dyn Error>> {
    // Red: a PID-named directory could be reused by another run. Green: the
    // fixture claims a private directory that outlives this fake bridge.
    let workspace = Workspace::new()?;
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    let port = listener.local_addr()?.port();
    // Red: the fake bridge never answered the challenge, so this test passed
    // on a pre-send challenge timeout misreported as unknown_outcome. Green:
    // it proves the challenge, the client sends select_all, and only the
    // mutation reply is withheld.
    let (method_tx, method_rx) = mpsc::channel();
    let (close_tx, close_rx) = mpsc::channel::<()>();
    std::thread::spawn(move || {
        let Ok((mut stream, _)) = listener.accept() else {
            return;
        };
        let mut reader = BufReader::new(stream.try_clone().expect("clone test stream"));
        let mut challenge = String::new();
        if reader.read_line(&mut challenge).is_err() {
            return;
        }
        let frame: Value = serde_json::from_str(challenge.trim()).unwrap_or(Value::Null);
        let nonce = frame["nonce"].as_str().unwrap_or("");
        let proof = challenge_answer("timeout-token", nonce);
        let _ = writeln!(stream, "{}", json!({"ok": true, "challenge": proof}));
        let mut request = String::new();
        let _ = reader.read_line(&mut request);
        let request: Value = serde_json::from_str(request.trim()).unwrap_or(Value::Null);
        let _ = method_tx.send(request["method"].as_str().unwrap_or("").to_owned());
        // A peer close can also produce `unknown_outcome`, so hold the socket
        // open until the test has seen the client's own reply deadline.
        let _ = close_rx.recv_timeout(Duration::from_secs(30));
    });
    let handshake_path = workspace.path("handshake.json");
    fs::write(
        &handshake_path,
        json!({"session_id": "timeout-session", "token": "timeout-token", "port": port})
            .to_string(),
    )?;

    let binary = env!("CARGO_BIN_EXE_photrez-agent");
    let response = mcp_call(
        binary,
        &workspace.root,
        &handshake_path,
        "select_all",
        json!({"document_id": "doc-1", "expected_version": 0}),
    )?;

    assert_eq!(
        method_rx.recv_timeout(Duration::from_secs(1))?,
        "select_all",
        "the mutation frame follows a valid proof"
    );
    // Red: the timeout was mapped to invalid_params (-32602), telling the
    // client its input was refused and nothing was applied. Green: the tool
    // reports that the write's outcome is unknown.
    assert!(response.get("error").is_none(), "{response}");
    assert_eq!(response["result"]["isError"], true);
    let text = response["result"]["content"][0]["text"]
        .as_str()
        .ok_or("timed-out write text missing")?;
    let body: Value = serde_json::from_str(text)?;
    assert_eq!(body["error"]["code"], "unknown_outcome");
    assert_eq!(body["write_may_have_applied"], true);
    let message = body["error"]["message"]
        .as_str()
        .ok_or("timed-out write message missing")?;
    assert!(
        message.contains("timed out"),
        "only the client's reply deadline explains this outcome: {message}"
    );
    let _ = close_tx.send(());
    Ok(())
}

#[test]
fn mcp_pre_send_challenge_timeout_is_rejected() -> Result<(), Box<dyn Error>> {
    let workspace = Workspace::new()?;
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    let port = listener.local_addr()?.port();
    // Read the challenge and never answer it. No mutation may be sent.
    std::thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            let mut line = String::new();
            let _ = BufReader::new(&mut stream).read_line(&mut line);
            std::thread::sleep(Duration::from_secs(7));
        }
    });
    let handshake_path = workspace.path("handshake.json");
    fs::write(
        &handshake_path,
        json!({"session_id": "pre-send", "token": "test-token", "port": port}).to_string(),
    )?;
    let binary = env!("CARGO_BIN_EXE_photrez-agent");
    let response = mcp_call(
        binary,
        &workspace.root,
        &handshake_path,
        "select_all",
        json!({"expected_version": 0}),
    )?;

    // Red: a pre-send challenge timeout was Unknown, so a write reported
    // unknown_outcome although no request left the process. Green: it is a
    // local rejection with no write_may_have_applied.
    assert_eq!(response["error"]["code"], -32602, "{response}");
    let message = response["error"]["message"]
        .as_str()
        .ok_or("rejection message missing")?;
    assert!(message.contains("timed out"), "{message}");
    Ok(())
}

#[test]
fn live_write_with_lost_reply_reports_an_unknown_outcome() -> Result<(), Box<dyn Error>> {
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    let port = listener.local_addr()?.port();
    let (sends_tx, sends_rx) = mpsc::channel();
    let (stop_tx, stop_rx) = mpsc::channel();
    // Accept every request, close each without a reply, and report what the
    // listener actually saw. The write may have committed, so a retry would
    // resend its expected_version.
    let server = std::thread::spawn(move || {
        listener
            .set_nonblocking(true)
            .expect("nonblocking listener");
        loop {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    // macOS inherits O_NONBLOCK from the nonblocking listener,
                    // so an accepted socket can read an empty line before the
                    // client's request arrives. Read this socket as blocking.
                    let _ = stream.set_nonblocking(false);
                    let mut line = String::new();
                    let _ = BufReader::new(&mut stream).read_line(&mut line);
                    let _ = sends_tx.send(line);
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    match stop_rx.try_recv() {
                        Ok(()) | Err(mpsc::TryRecvError::Disconnected) => break,
                        Err(mpsc::TryRecvError::Empty) => {
                            std::thread::sleep(Duration::from_millis(10));
                        }
                    }
                }
                Err(_) => break,
            }
        }
    });
    let handshake = json!({"session_id": "lost-reply", "token": "t", "port": port});
    let body = raw_body(&handshake, "select_all", json!({"expected_version": 0}));
    let response = live_request(
        &handshake,
        body,
        std::time::Instant::now() + Duration::from_secs(2),
    )?;

    // Red: the listener sent a literal 1 after one accept, so the assertion
    // could not see a second connection made after the lost reply. Green: the
    // listener stays open and reports each request, so a retry is observable
    // and fails the assertion.
    assert_eq!(response["error"]["code"], "unknown_outcome");
    assert_eq!(response["write_may_have_applied"], true);
    let first = sends_rx.recv_timeout(Duration::from_secs(1))?;
    assert!(!first.is_empty(), "the first write reached the bridge");
    let retry_arrived = sends_rx.recv_timeout(Duration::from_millis(300)).is_ok();
    stop_tx.send(())?;
    server.join().expect("fake bridge exits");
    assert!(
        !retry_arrived,
        "no second request arrived after the lost reply"
    );
    Ok(())
}

#[test]
fn live_bridge_success_and_all_refusals() -> Result<(), Box<dyn Error>> {
    // The macOS runner does not keep a stable GUI session for a live bridge
    // handshake; Windows and Linux cover this path.
    if cfg!(target_os = "macos") {
        eprintln!("SKIP live bridge: no stable GUI session on macOS runner");
        return Ok(());
    }
    // The test-consent override is compiled only into debug editors. A release
    // editor always requires real consent, so injected-consent cases are gated.
    if cfg!(debug_assertions) {
        let app = launch_live("write", Some("write"), false)?;
        let handshake_path = app.handshake_path.clone();

        let state = run_live_cli(&handshake_path, &["--method", "state"])?;
        assert_eq!(state["ok"], true, "{state}");
        let version = state["result"]["document_version"]
            .as_u64()
            .ok_or("document version missing")?;
        let document_id = state["result"]["document_id"]
            .as_str()
            .ok_or("document id missing")?
            .to_owned();
        let generation = state["result"]["session_generation"]
            .as_u64()
            .ok_or("session generation missing")?;
        let layer = state["result"]["layers"]
            .as_array()
            .and_then(|layers| layers.first())
            .ok_or("layers missing")?;
        let layer_id = layer["layer_id"]
            .as_str()
            .ok_or("layer id missing")?
            .to_owned();

        let changed = run_live_cli(
            &handshake_path,
            &[
                "--method",
                "set-layer-visibility",
                "--layer",
                &layer_id,
                "--visible",
                "false",
                "--expected-version",
                &version.to_string(),
                "--document-id",
                &document_id,
                "--session-generation",
                &generation.to_string(),
            ],
        )?;
        assert_eq!(changed["ok"], true);

        let after = live_request(
            &app.handshake,
            raw_body(&app.handshake, "state", json!({})),
            live_deadline(),
        )?;
        assert_eq!(after["result"]["document_version"], version + 1);
        assert_eq!(after["result"]["layers"][0]["visible"], false);

        let mut wrong_session = raw_body(&app.handshake, "state", json!({}));
        wrong_session["session_id"] = json!("other-session");
        let result = live_request(&app.handshake, wrong_session, live_deadline())?;
        assert_eq!(result["error"]["code"], "session_unknown");

        let mut wrong_token = raw_body(&app.handshake, "state", json!({}));
        wrong_token["token"] = json!("wrong-token");
        let result = live_request(&app.handshake, wrong_token, live_deadline())?;
        assert_eq!(result["error"]["code"], "token_rejected");

        let conflict = live_request(
            &app.handshake,
            raw_body(
                &app.handshake,
                "set-layer-visibility",
                json!({"layer_id": layer_id.clone(), "visible": true, "expected_version": 0}),
            ),
            live_deadline(),
        )?;
        assert_eq!(conflict["error"]["code"], "version_conflict");

        let current = after["result"]["document_version"]
            .as_u64()
            .ok_or("version missing")?;
        let undone = live_request(
            &app.handshake,
            raw_body(&app.handshake, "undo", json!({"expected_version": current})),
            live_deadline(),
        )?;
        assert_eq!(undone["ok"], true);

        drop(app);
    }

    // This refusal needs no injected consent, so it also runs in release.
    let no_consent = launch_live("noconsent", None, false)?;
    let result = live_request(
        &no_consent.handshake,
        raw_body(&no_consent.handshake, "state", json!({})),
        live_deadline(),
    )?;
    assert_eq!(result["error"]["code"], "consent_required");
    drop(no_consent);

    if cfg!(debug_assertions) {
        let expired = launch_live("expired", Some("read"), true)?;
        let result = live_request(
            &expired.handshake,
            raw_body(&expired.handshake, "state", json!({})),
            live_deadline(),
        )?;
        assert_eq!(result["error"]["code"], "consent_expired");
    }
    Ok(())
}
