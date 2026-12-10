use std::cell::RefCell;
use std::collections::HashMap;
use std::error::Error;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use photrez_agent::agent::{Agent, Operation};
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
    let binary = agent_binary();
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

/// The agent binary belongs to `photrez-agent`, so `CARGO_BIN_EXE` is not set
/// for this package's tests. Cargo mirrors every workspace binary into the
/// workspace target directory; resolve that directory from the manifest, with a
/// walk up from this test executable as the fallback for split target layouts.
/// Package-only runs (`cargo test -p photrez --test agent`) must build it first.
#[allow(clippy::expect_used, clippy::panic)] // Test helper: a missing path is unrecoverable.
fn agent_binary() -> String {
    let name = format!("photrez-agent{}", std::env::consts::EXE_SUFFIX);
    let executable = std::env::current_exe().expect("test executable path");
    // Read the profile from this test executable: a stale binary in the other
    // profile must never satisfy the lookup.
    let profile = if executable
        .components()
        .any(|component| component.as_os_str() == "release")
    {
        "release"
    } else {
        "debug"
    };
    let mut roots = Vec::new();
    if let Some(directory) = std::env::var_os("CARGO_TARGET_DIR") {
        roots.push(PathBuf::from(directory));
    }
    if let Some(workspace) = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2) {
        roots.push(workspace.join("target"));
    }
    for root in roots {
        let candidate = root.join(profile).join(&name);
        if candidate.is_file() {
            return candidate.to_string_lossy().into_owned();
        }
    }
    let mut directory = executable
        .parent()
        .expect("test executable has a parent")
        .to_path_buf();
    for _ in 0..8 {
        if let Some(found) = agent_binary_in(&directory, &name) {
            return found;
        }
        if !directory.pop() {
            break;
        }
    }
    panic!(
        "{name} is missing from the {profile} profile; run `cargo build -p photrez-agent` first"
    );
}

fn agent_binary_in(directory: &Path, name: &str) -> Option<String> {
    let direct = directory.join(name);
    if direct.is_file() {
        return Some(direct.to_string_lossy().into_owned());
    }
    let mut newest: Option<(std::time::SystemTime, PathBuf)> = None;
    let mut pending = vec![directory.join("build").join("photrez-agent")];
    while let Some(directory) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(&directory) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                pending.push(path);
            } else if path.file_name().is_some_and(|file| file == name) {
                let modified = entry
                    .metadata()
                    .and_then(|metadata| metadata.modified())
                    .unwrap_or(std::time::SystemTime::UNIX_EPOCH);
                if newest.as_ref().is_none_or(|(time, _)| modified > *time) {
                    newest = Some((modified, path));
                }
            }
        }
    }
    newest.map(|(_, path)| path.to_string_lossy().into_owned())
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
    let binary = agent_binary();
    // The launcher's workspace root is already resolved. Use the handshake path
    // it exposes instead of rebuilding a path from the process id.
    let handshake = app.handshake_path.clone();
    let read_root = handshake
        .parent()
        .ok_or("handshake has no parent directory")?;

    let state = mcp_call(&binary, read_root, &handshake, "state", json!({}))?;
    assert_eq!(state["result"]["isError"], false, "{state}");
    let state_text = state["result"]["content"][0]["text"]
        .as_str()
        .ok_or("state text missing")?;
    let state_value: Value = serde_json::from_str(state_text)?;
    assert_eq!(state_value["ok"], true);
    let version = state_value["result"]["document_version"]
        .as_u64()
        .ok_or("version missing")?;

    let snapshot = mcp_call(&binary, read_root, &handshake, "ui-snapshot", json!({}))?;
    if a11y {
        assert_eq!(snapshot["result"]["isError"], false);
    }

    let changed = mcp_call(
        &binary,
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
    let rejected = mcp_call(&binary, read_root, &outside_path, "state", json!({}))?;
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
    let rejected = mcp_call(&binary, read_root, &inside_path, "state", json!({}))?;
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
    let missing = mcp_call(&binary, &workspace.root, &missing_path, "state", json!({}))?;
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
