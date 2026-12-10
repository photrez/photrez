//! Opt-in loopback bridge for live editor control.
//!
//! The bridge never writes files and never owns document state. Requests are
//! executed against the open session's core registry on the UI thread, through
//! the same authority the application uses. No listener exists unless a live
//! session is explicitly started.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::RecvTimeoutError;
use std::sync::mpsc::Sender;
use std::sync::mpsc::channel;
use std::thread;
use std::time::{Duration, Instant};

use gpui_kit::{App as AppContext, Context, Entity, WeakEntity};
use photrez_core::document::content::{BasicAdjustment, BlendMode, LayerType, SelectionState};
use photrez_core::protocol::{
    CONTRACT_VERSION, Command, CommandEnvelope, LockKind, TransformPatch,
};
use serde_json::{Map, Value, json};

use crate::app::App as PhotrezApp;

const CONSENT_LIFETIME: Duration = Duration::from_secs(30 * 60);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(2);
// The editor answers on its UI thread. A stalled frame must not pin the single
// listener slot, so the reply wait is bounded like the request read.
const REPLY_TIMEOUT: Duration = Duration::from_secs(30);
// A UI snapshot can serialize a large accessibility tree. A short write
// timeout truncates that response on slower machines, so keep a separate,
// generous ceiling for replies.
const RESPONSE_TIMEOUT: Duration = Duration::from_secs(30);
const POLL_INTERVAL: Duration = Duration::from_millis(25);
// Bound a request line so a client that never sends a newline cannot grow the
// buffer without limit. The deadline below starts with the connection and does
// not move as bytes arrive.
const MAX_REQUEST_BYTES: usize = 64 * 1024;
// Short reads let the loop observe the deadline and cancellation promptly.
const READ_SLICE: Duration = Duration::from_millis(50);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BridgeConsent {
    None,
    Read,
    ReadWrite,
}

pub(crate) struct BridgeRequest {
    pub session_id: String,
    pub token: String,
    pub method: String,
    pub params: Value,
    pub reply: Sender<Value>,
}

/// The handshake file this session published, with the exact text it wrote.
/// Dropping it removes the file, so a later launch can reuse the same path.
struct HandshakeFile {
    path: PathBuf,
    written: String,
}

impl Drop for HandshakeFile {
    fn drop(&mut self) {
        use std::sync::atomic::{AtomicU64, Ordering};

        static NEXT_TRASH: AtomicU64 = AtomicU64::new(0);

        let Some(file_name) = self.path.file_name() else {
            return;
        };
        // Claim the current entry with a no-replace hard link: the link
        // snapshots whichever inode the path names right now, fails
        // instead of replacing an occupied stale name, and the content
        // checks below run on that claimed inode.
        let mut claimed = None;
        for _ in 0..16 {
            let trash = self.path.with_file_name(format!(
                ".{}.stale-{}.{}.tmp",
                file_name.to_string_lossy(),
                std::process::id(),
                NEXT_TRASH.fetch_add(1, Ordering::Relaxed)
            ));
            match std::fs::hard_link(&self.path, &trash) {
                Ok(()) => {
                    claimed = Some(trash);
                    break;
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(_) => return,
            }
        }
        let Some(trash) = claimed else {
            return;
        };
        if std::fs::read_to_string(&trash).is_ok_and(|text| text == self.written)
            && std::fs::read_to_string(&self.path).is_ok_and(|text| text == self.written)
        {
            let _ = std::fs::remove_file(&self.path);
        }
        let _ = std::fs::remove_file(&trash);
    }
}

pub(crate) struct Bridge {
    pub session_id: String,
    pub token: String,
    pub consent: BridgeConsent,
    pub consent_expires: Option<Instant>,
    /// Generation of the current grant. A stale expiry redraw is ignored.
    pub consent_generation: u64,
    /// One-shot redraw armed for this grant's deadline. Dropped on renew or
    /// revoke so it cannot repaint a later grant.
    pub consent_redraw: Option<gpui_kit::Task<()>>,
    pub cancel: Arc<AtomicBool>,
    /// Handshake file created by this session, removed when the bridge stops.
    handshake: Option<HandshakeFile>,
    // Document reported by the last state read. Writes must target it so a
    // tab switch cannot redirect an edit to a different document.
    pub state_doc_id: Option<String>,
    // Generation of that state read. A write prepared from an older read is
    // rejected even when the document id and version still match.
    pub state_generation: u64,
    // Document version reported by that state read. A write must reuse it, so
    // an edit reply cannot re-bind an older snapshot to a newer version.
    pub state_version: u64,
    /// Identity generation for the active loaded-document instance. A tree
    /// captured before a same-id replacement is not valid for the new instance.
    pub document_instance_generation: u64,
}

fn error(code: &str, message: &str) -> Value {
    let next_action = match code {
        "ui_unavailable" => "Connect assistive technology to the editor or retry on a later frame.",
        "consent_required" => "Grant read or write access in the editor consent dialog.",
        "consent_expired" => "Grant access again in the editor consent dialog.",
        "version_conflict" => "Read state again and retry with the new document_version.",
        "document_conflict" => "Read state again for the active document and retry.",
        "text_edit_open" => "Finish or cancel the text edit, then retry.",
        "no_document" => "Open a document and retry.",
        "session_unknown" => "Start a new live session from the editor.",
        "token_rejected" => "Use the token from the current handshake file.",
        "request_timeout" => {
            "The outcome is unknown: the editor may still apply this write. Read the document state before retrying."
        }
        _ => "Check the request and retry.",
    };
    json!({"ok": false, "error": {"code": code, "message": message, "next_action": next_action}})
}

/// The crop budgets are shared with the headless adapter, which reports a
/// `OperationError`. The bridge returns that refusal without rebuilding it.
fn operation_error(error: photrez_storage::error::OperationError) -> Value {
    json!({
        "ok": false,
        "error": {
            "code": error.code,
            "message": error.message,
            "next_action": error.next_action,
        },
    })
}

fn respond(reply: Sender<Value>, value: Value) {
    let _ = reply.send(value);
}

fn command_enablement(entries: &[(&str, bool, &'static str)]) -> (Value, Vec<Value>, Vec<Value>) {
    let mut map = Map::new();
    let mut available = Vec::new();
    let mut unavailable = Vec::new();
    for (name, enabled, reason) in entries {
        map.insert(
            (*name).to_owned(),
            json!({
                "available": *enabled,
                "reason": if *enabled { Value::Null } else { json!(reason) },
            }),
        );
        if *enabled {
            available.push(json!(name));
        } else {
            unavailable.push(json!({"name": name, "reason": reason}));
        }
    }
    (Value::Object(map), available, unavailable)
}

type ActiveCore = (
    String,
    u64,
    bool,
    Vec<Value>,
    Option<SelectionState>,
    (f64, f64),
    Vec<Value>,
);

// The client caps a state frame at 64 MiB. A JSON value per channel costs more
// than the byte itself, so bound previews before allocating the value array.
const MAX_PREVIEW_PIXELS: f64 = 1_000_000.0;

fn preview_within_budget(width: f64, height: f64) -> bool {
    width > 0.0 && height > 0.0 && width * height <= MAX_PREVIEW_PIXELS
}

/// Decoded bytes after rasterizing a layer onto the current document, or the
/// reason the result cannot be committed. The per-document limit is inclusive:
/// a total exactly at it is valid, the same rule the loader applies on open.
fn rasterize_decoded_total(current_bytes: u64, width: u32, height: u32) -> Result<u64, String> {
    let added =
        crate::services::ptz_limits::decoded_rgba_bytes(u64::from(width), u64::from(height))
            .map_err(|error| format!("{error}"))?;
    let total = current_bytes.saturating_add(added);
    if total <= crate::services::ptz_limits::MAX_DOCUMENT_DECODED_RGBA_BYTES {
        Ok(total)
    } else {
        Err(format!(
            "rasterizing decodes to {total} bytes; the per-document limit is {}",
            crate::services::ptz_limits::MAX_DOCUMENT_DECODED_RGBA_BYTES
        ))
    }
}

fn render_bytes(loaded: &crate::services::document::LoadedDocument) -> Vec<Value> {
    let Some(content) = loaded.content_snapshot() else {
        return Vec::new();
    };
    if !preview_within_budget(content.width, content.height) {
        return Vec::new();
    }
    let Ok(rendered) = photrez_core::render::compositor::composite_layers_with_font_data(
        content,
        &loaded.registry,
        Some(crate::INTER),
    ) else {
        return Vec::new();
    };
    rendered
        .pixels
        .iter()
        .map(|byte| Value::from(*byte))
        .collect()
}

fn crop_params(params: &Value) -> Option<(f64, f64, f64, f64)> {
    let num = |key: &str| {
        params
            .get(key)
            .and_then(Value::as_f64)
            .filter(|value| value.is_finite())
    };
    let (x, y, width, height) = (num("x"), num("y"), num("width"), num("height"));
    if width.is_some_and(|value| value < 1.0) || height.is_some_and(|value| value < 1.0) {
        return None;
    }
    Some((x?, y?, width?, height?))
}

fn crop_size_within_limit(width: f64, height: f64) -> bool {
    let limit = crate::services::ptz_limits::MAX_LAYER_DIMENSION as f64;
    width <= limit && height <= limit
}

fn delete_cropped_pixels_param(params: &Value) -> Result<bool, Value> {
    match params.get("delete_cropped_pixels") {
        Some(Value::Bool(value)) => Ok(*value),
        Some(_) => Err(error(
            "invalid_input",
            "delete_cropped_pixels must be a boolean",
        )),
        None => Ok(true),
    }
}

/// Optional arguments a live `apply_crop` accepts. An explicit value is
/// validated and forwarded; an absent key keeps the rectangle-only crop.
#[derive(Debug, Default)]
struct LiveCropOptions {
    rotation: Option<f64>,
    target_width: Option<f64>,
    target_height: Option<f64>,
    fill_background: Option<[u8; 4]>,
}

fn live_crop_options(params: &Value) -> Result<LiveCropOptions, Value> {
    let rotation = match params.get("rotation") {
        None => None,
        Some(value) => {
            let Some(radians) = value.as_f64().filter(|value| value.is_finite()) else {
                return Err(error("invalid_input", "rotation must be a finite number"));
            };
            let Some(degrees) = live_angle_degrees(radians) else {
                return Err(error(
                    "invalid_input",
                    "rotation must convert to a finite degree value",
                ));
            };
            Some(degrees)
        }
    };
    let target = |key: &str| -> Result<Option<f64>, Value> {
        let Some(value) = params.get(key) else {
            return Ok(None);
        };
        let limit = crate::services::ptz_limits::MAX_LAYER_DIMENSION as f64;
        let Some(number) = value.as_f64().filter(|value| value.is_finite()) else {
            return Err(error(
                "invalid_input",
                &format!("{key} must be a finite number"),
            ));
        };
        if number <= 0.0 || number > limit || number.fract() != 0.0 {
            return Err(error(
                "invalid_input",
                &format!("{key} must be whole pixels within the layer limit"),
            ));
        }
        Ok(Some(number))
    };
    let target_width = target("target_width")?;
    let target_height = target("target_height")?;
    if target_width.is_some() != target_height.is_some() {
        return Err(error(
            "invalid_input",
            "target_width and target_height must be supplied together",
        ));
    }
    let fill_background = match params.get("fill_background") {
        None => None,
        Some(Value::String(text)) => {
            let Some(color) = photrez_core::protocol::parse_rgba_hex(text) else {
                return Err(error(
                    "invalid_input",
                    "fill_background must be #RGB, #RRGGBB, or #RRGGBBAA",
                ));
            };
            Some(color)
        }
        Some(_) => return Err(error("invalid_input", "fill_background must be a string")),
    };
    Ok(LiveCropOptions {
        rotation,
        target_width,
        target_height,
        fill_background,
    })
}

fn document_binding_mismatch(bound: Option<&str>, doc_id: &str) -> bool {
    bound.is_some_and(|bound| bound != doc_id)
}

/// A grant that existed but passed its deadline is different from no grant:
/// the shell offers renewal only in the first case.
fn consent_expired(bridge: &Bridge) -> bool {
    bridge.consent != BridgeConsent::None
        && bridge.consent_expires.is_none_or(|at| Instant::now() >= at)
}

/// The deadline of the current, still-live grant. No grant, no consent, or an
/// already passed deadline yields nothing, so no redraw is armed for it.
fn consent_redraw_deadline(bridge: Option<&Bridge>) -> Option<(u64, Instant)> {
    let bridge = bridge?;
    let deadline = (bridge.consent != BridgeConsent::None)
        .then_some(bridge.consent_expires)
        .flatten()
        .filter(|at| Instant::now() < *at)?;
    Some((bridge.consent_generation, deadline))
}

/// A write must name the document and state read it was prepared from.
/// `expected_version` alone cannot tell two documents apart when their
/// versions happen to match, so the prepared id, generation and version all
/// travel. Requiring the version from that same read forces a fresh `state`
/// after every edit, so a write never pairs new data with an old snapshot.
fn write_binding_error(
    bound: Option<&str>,
    params: &Value,
    doc_id: &str,
    current_generation: u64,
    state_version: u64,
) -> Option<Value> {
    if bound.is_none() {
        return Some(error(
            "document_conflict",
            "Read state before writing to bind the request to a document",
        ));
    }
    if document_binding_mismatch(bound, doc_id) {
        return Some(error(
            "document_conflict",
            "The active document changed since the last state read",
        ));
    }
    let Some(prepared) = params.get("document_id").and_then(Value::as_str) else {
        return Some(error("invalid_input", "document_id is required for writes"));
    };
    if prepared != doc_id {
        return Some(error(
            "document_conflict",
            "The write was prepared for a different document",
        ));
    }
    let Some(generation) = params.get("session_generation").and_then(Value::as_u64) else {
        return Some(error(
            "invalid_input",
            "session_generation is required for writes",
        ));
    };
    if generation != current_generation {
        return Some(error(
            "document_conflict",
            "The write was prepared for an earlier session",
        ));
    }
    let Some(expected) = params.get("expected_version").and_then(Value::as_u64) else {
        return Some(error("invalid_input", "expected_version is required"));
    };
    if expected != state_version {
        return Some(error(
            "version_conflict",
            "The write must use the document_version from the state read it was prepared from",
        ));
    }
    None
}

/// Live tool specs document rotation and selection angles in radians. Core
/// stores degrees, so convert at the bridge boundary before geometry or a
/// no-op comparison sees the value. A large finite radian value can overflow to
/// infinity in degrees, which core rejects as invalid geometry; report that as
/// invalid input instead of an internal error.
fn live_angle_degrees(radians: f64) -> Option<f64> {
    let degrees = radians.to_degrees();
    degrees.is_finite().then_some(degrees)
}

/// State replies speak the same radians as requests. Core stores degrees,
/// so convert only the serialized copy; internal no-op comparisons keep
/// using the stored degrees.
fn state_layers_in_radians(layers: &[Value]) -> Vec<Value> {
    layers
        .iter()
        .map(|layer| {
            let mut layer = layer.clone();
            if let Some(slot) = layer.pointer_mut("/transform/rotation")
                && let Some(rotation) = slot.as_f64()
            {
                *slot = json!(rotation.to_radians());
            }
            layer
        })
        .collect()
}

/// True when renaming `layer_id` to `name` keeps the serialized document
/// metadata within the loader's budget. The content serialization is the
/// bulk of document.json; a small slack covers the file envelope fields
/// it does not include.
fn rename_metadata_fits(
    content: &photrez_core::document::content::PtzDocumentContent,
    layer_id: &str,
    name: &str,
) -> bool {
    let mut draft = content.clone();
    let Some(layer) = draft.layers.iter_mut().find(|layer| layer.id == layer_id) else {
        return true;
    };
    layer.name = name.to_owned();
    serde_json::to_vec(&draft).is_ok_and(|bytes| {
        bytes.len() as u64 + 4096 <= crate::services::ptz_limits::MAX_DOCUMENT_JSON_BYTES
    })
}

fn state_selection_in_radians(selection: &Option<SelectionState>) -> Value {
    let mut value = serde_json::to_value(selection).unwrap_or(Value::Null);
    if let Some(slot) = value.pointer_mut("/angle")
        && let Some(angle) = slot.as_f64()
    {
        *slot = json!(angle.to_radians());
    }
    value
}

/// Final pixel dimensions must be whole numbers. Fractional crop origins stay
/// valid, so only the size is checked here.
fn integral_pixel_dimensions(width: f64, height: f64) -> bool {
    width.fract() == 0.0 && height.fract() == 0.0
}

/// A full-frame crop is a no-op only when no selection is present. With a
/// selection, the crop must reach core so the selection can be cleared.
fn crop_canvas_is_unchanged(
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    doc_w: f64,
    doc_h: f64,
    has_selection: bool,
) -> bool {
    !has_selection
        && x == 0.0
        && y == 0.0
        && (doc_w - width).abs() < f64::EPSILON
        && (doc_h - height).abs() < f64::EPSILON
}

/// A missing `aria.disabled` is unknown, not enabled. Only a boolean source
/// can decide the control's enabled state; command enablement is a different
/// concept and must not be substituted here.
fn control_enabled(node: &Value) -> Value {
    node.get("aria")
        .and_then(|aria| aria.get("disabled"))
        .and_then(Value::as_bool)
        .map(|disabled| json!(!disabled))
        .unwrap_or(Value::Null)
}

/// serde_json may sort object keys or keep insertion order depending on the
/// features unified into the build. A first-sorting key carries the document
/// binding so an oversized state frame exposes it before the pixel array in
/// either case.
fn ordered_state_binding(doc_id: &str, version: u64, generation: u64) -> Value {
    json!({
        "document_id": doc_id,
        "document_version": version,
        "session_generation": generation,
    })
}

fn wants_render_bytes(method: &str) -> bool {
    matches!(method, "state")
}

fn viewport_value(app: &PhotrezApp) -> Value {
    let Some(camera) = app.effective_camera() else {
        return Value::Null;
    };
    let viewport = app.viewport_size();
    json!({
        "camera": {"x": camera.x, "y": camera.y, "zoom": camera.zoom},
        "viewport": viewport.map(|(width, height)| json!({"width": width, "height": height}))
            .unwrap_or(Value::Null),
    })
}

fn layer_by_id<'a>(layers: &'a [Value], id: &str) -> Option<&'a Value> {
    layers.iter().find(|layer| layer["layer_id"] == id)
}

/// A same-name rename still changes a Background layer: core clears the
/// Background flag and its position and rotation locks.
fn rename_is_unchanged(layer: &Value, name: &str, is_background: bool) -> bool {
    layer["name"] == name && !is_background
}

/// A visibility request that matches the current state needs no command.
fn visibility_is_unchanged(layer: &Value, visible: bool) -> bool {
    layer
        .get("visible")
        .and_then(Value::as_bool)
        .is_some_and(|current| current == visible)
}

/// Selection arms change engine-local state and commit no history entry.
/// The editor applies them through the shared command seam without a dirty
/// marker, so the bridge uses that seam for the same arms.
fn is_selection_only_command(command: &Command) -> bool {
    matches!(
        command,
        Command::SelectAll
            | Command::ClearSelection
            | Command::SetSelection { .. }
            | Command::InvertSelection
    )
}

/// Core clamps every adjustment channel to [-100, 100] on write. Normalize
/// before comparing so a clamped request is never reported as a saved edit.
fn normalized_adjustment(brightness: f64, contrast: f64, saturation: f64) -> BasicAdjustment {
    BasicAdjustment {
        brightness: brightness.clamp(-100.0, 100.0),
        contrast: contrast.clamp(-100.0, 100.0),
        saturation: saturation.clamp(-100.0, 100.0),
    }
}

/// Mirror core's Reorder arm: remove and reinsert, then pin the Background at
/// the bottom. Returns `None` when core refuses a move of the Background.
fn projected_reorder_order<'a>(
    layers: &'a [Value],
    from: usize,
    to: usize,
    background_id: Option<&str>,
) -> Option<Vec<&'a str>> {
    let moved_id = layers.get(from)?["layer_id"].as_str()?;
    if background_id == Some(moved_id) {
        return None;
    }
    let mut ids: Vec<&'a str> = layers
        .iter()
        .map(|layer| layer["layer_id"].as_str())
        .collect::<Option<Vec<_>>>()?;
    let moved_id = ids.remove(from);
    ids.insert(to.min(ids.len()), moved_id);
    if let Some(background_id) = background_id
        && let Some(pos) = ids.iter().position(|id| *id == background_id)
        && pos + 1 != ids.len()
    {
        let id = ids.remove(pos);
        ids.push(id);
    }
    Some(ids)
}

/// Read one request line under an absolute deadline and a byte ceiling.
/// Returns `None` on timeout, oversize input, cancellation, or invalid UTF-8.
fn read_request_line(mut stream: &TcpStream, cancel: &AtomicBool) -> Option<String> {
    let _ = stream.set_read_timeout(Some(READ_SLICE));
    let deadline = Instant::now() + REQUEST_TIMEOUT;
    let mut line: Vec<u8> = Vec::with_capacity(256);
    let mut buf = [0_u8; 1024];
    loop {
        if cancel.load(Ordering::Relaxed) || Instant::now() >= deadline {
            return None;
        }
        match stream.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                if let Some(end) = buf[..n].iter().position(|&byte| byte == b'\n') {
                    if line.len() + end > MAX_REQUEST_BYTES {
                        return None;
                    }
                    line.extend_from_slice(&buf[..end]);
                    return String::from_utf8(line).ok();
                }
                if line.len() + n > MAX_REQUEST_BYTES {
                    return None;
                }
                line.extend_from_slice(&buf[..n]);
            }
            Err(ref kind)
                if kind.kind() == std::io::ErrorKind::WouldBlock
                    || kind.kind() == std::io::ErrorKind::TimedOut =>
            {
                continue;
            }
            Err(_) => return None,
        }
    }
    String::from_utf8(line).ok()
}

/// Proof that the loopback peer knows the session token. The token has 128
/// random bits, so a listener that cannot read the owner-only handshake file
/// cannot forge this value. The client computes the same digest before sending
/// request parameters.
fn challenge_proof(token: &str, nonce: &str) -> String {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    let mut hasher = DefaultHasher::new();
    token.hash(&mut hasher);
    nonce.hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

fn handle_connection(
    mut stream: TcpStream,
    requests: Sender<BridgeRequest>,
    cancel: &AtomicBool,
    token: &str,
) {
    let _ = stream.set_write_timeout(Some(RESPONSE_TIMEOUT));
    // A client may first challenge the peer to prove it owns the session
    // token. Only then does it send the real request on the same connection.
    let mut parsed: Option<Value> = None;
    for _ in 0..2 {
        let line = match read_request_line(&stream, cancel) {
            Some(line) => line,
            None => return,
        };
        match serde_json::from_str(line.trim()) {
            Ok(value) => parsed = Some(value),
            Err(_) => {
                let _ = stream.write_all(b"{\"ok\":false,\"error\":{\"code\":\"invalid_input\",\"message\":\"Malformed request\"}}\n");
                return;
            }
        }
        let method = parsed
            .as_ref()
            .and_then(|value| value.get("method"))
            .and_then(Value::as_str);
        if method == Some("challenge") {
            let nonce = parsed
                .as_ref()
                .and_then(|value| value.get("nonce"))
                .and_then(Value::as_str)
                .unwrap_or("");
            let proof = challenge_proof(token, nonce);
            let text = format!("{}\n", json!({"ok": true, "challenge": proof}));
            if stream.write_all(text.as_bytes()).is_err() {
                return;
            }
            parsed = None;
            continue;
        }
        break;
    }
    let Some(parsed) = parsed else {
        return;
    };
    let (reply_tx, reply_rx) = channel();
    let request = BridgeRequest {
        session_id: parsed
            .get("session_id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned(),
        token: parsed
            .get("token")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned(),
        method: parsed
            .get("method")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned(),
        params: parsed.get("params").cloned().unwrap_or_else(|| json!({})),
        reply: reply_tx,
    };
    if requests.send(request).is_err() {
        return;
    }
    // The editor answers on its UI thread; a stalled frame must not pin the
    // listener forever, so the wait is bounded.
    let response = match reply_rx.recv_timeout(REPLY_TIMEOUT) {
        Ok(value) => value,
        Err(RecvTimeoutError::Timeout) => error(
            "request_timeout",
            "The editor did not answer the request in time",
        ),
        Err(RecvTimeoutError::Disconnected) => {
            error("request_cancelled", "The request was cancelled")
        }
    };
    let mut text = serde_json::to_string(&response).unwrap_or_else(|_| "{}".to_owned());
    text.push('\n');
    let _ = stream.write_all(text.as_bytes());
}

fn serve(
    listener: TcpListener,
    cancel: Arc<AtomicBool>,
    requests: Sender<BridgeRequest>,
    token: String,
) {
    let _ = listener.set_nonblocking(true);
    while !cancel.load(Ordering::Relaxed) {
        match listener.accept() {
            Ok((stream, _)) => handle_connection(stream, requests.clone(), &cancel, &token),
            Err(ref kind) if kind.kind() == std::io::ErrorKind::WouldBlock => {
                thread::sleep(POLL_INTERVAL);
            }
            Err(_) => break,
        }
    }
}

/// Builds a handshake token from fresh random bytes. The process id and the
/// listening port are deliberately not inputs, so a local process cannot
/// predict the token from public process information.
fn bridge_token() -> Option<String> {
    let mut bytes = [0_u8; 32];
    getrandom::fill(&mut bytes).ok()?;
    let mut token = String::with_capacity(70);
    token.push_str("token-");
    const HEX: &[u8; 16] = b"0123456789abcdef";
    for byte in bytes {
        token.push(char::from(HEX[(byte >> 4) as usize]));
        token.push(char::from(HEX[(byte & 0x0f) as usize]));
    }
    Some(token)
}

/// Win32 DACL work for the token file. The SDK entry points are declared here
/// so no crate is added; advapi32 and kernel32 are present in every Windows
/// process. The DACL is set before the first token byte is written.
#[cfg(windows)]
mod handshake_acl {
    #![allow(unsafe_code)]
    // SAFETY: only token, SID and named-object DACL calls; every buffer is owned here.
    // Win32 declarations are kept together even when a test-only or alternate
    // path does not call every entry point.
    #![allow(dead_code)]

    use std::ffi::{OsStr, c_void};
    use std::mem::size_of;
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;
    use std::ptr;

    type Handle = *mut c_void;
    type Sid = *mut c_void;

    const TOKEN_QUERY: u32 = 0x0008;
    const TOKEN_USER_CLASS: u32 = 1;
    const ERROR_INSUFFICIENT_BUFFER: u32 = 122;
    const ERROR_SUCCESS: u32 = 0;
    const SE_FILE_OBJECT: u32 = 1;
    const DACL_SECURITY_INFORMATION: u32 = 0x0004;
    // Inherited entries would let other users read through the parent directory.
    const PROTECTED_DACL_SECURITY_INFORMATION: u32 = 0x8000_0000;
    const GENERIC_ALL: u32 = 0x1000_0000;
    #[cfg(test)]
    const FILE_ALL_ACCESS: u32 = 0x001F_01FF;
    const ACCESS_ALLOWED_ACE_TYPE: u8 = 0;
    const ACL_REVISION: u8 = 2;

    #[repr(C)]
    struct SidAndAttributes {
        sid: Sid,
        _attributes: u32,
    }

    #[repr(C)]
    struct TokenUser {
        user: SidAndAttributes,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> Handle;
        fn GetLastError() -> u32;
        fn CloseHandle(handle: Handle) -> i32;
        fn LocalFree(memory: *mut c_void) -> *mut c_void;
    }

    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn OpenProcessToken(process: Handle, desired_access: u32, token: *mut Handle) -> i32;
        fn GetTokenInformation(
            token: Handle,
            class: u32,
            information: *mut c_void,
            length: u32,
            returned: *mut u32,
        ) -> i32;
        fn SetNamedSecurityInfoW(
            name: *mut u16,
            object_type: u32,
            security_info: u32,
            owner: Sid,
            group: Sid,
            dacl: *const c_void,
            sacl: *const c_void,
        ) -> u32;
        fn GetNamedSecurityInfoW(
            name: *mut u16,
            object_type: u32,
            security_info: u32,
            owner: *mut Sid,
            group: *mut Sid,
            dacl: *mut *mut c_void,
            sacl: *mut *mut c_void,
            descriptor: *mut *mut c_void,
        ) -> u32;
        fn GetAclInformation(
            acl: *mut c_void,
            information: *mut c_void,
            length: u32,
            class: u32,
        ) -> i32;
        fn GetAce(acl: *mut c_void, index: u32, ace: *mut *mut c_void) -> i32;
    }

    fn wide_name(path: &Path) -> Vec<u16> {
        OsStr::new(path.as_os_str())
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    /// SID length from its revision and sub-authority count.
    fn sid_len(sid: *const u8) -> Option<usize> {
        unsafe { (*sid == 1).then_some(8 + 4 * (*sid.add(1) as usize)) }
    }

    /// Copy the current user's SID out of the process token.
    fn current_user_sid() -> Option<Vec<u8>> {
        let mut token: Handle = ptr::null_mut();
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
            return None;
        }
        // u64 words keep the SID pointer inside TOKEN_USER aligned.
        let mut buffer = vec![0_u64; 64];
        let used = loop {
            let mut returned = 0_u32;
            if unsafe {
                GetTokenInformation(
                    token,
                    TOKEN_USER_CLASS,
                    buffer.as_mut_ptr().cast(),
                    (buffer.len() * size_of::<u64>()) as u32,
                    &mut returned,
                )
            } != 0
            {
                break Some(returned as usize);
            }
            if unsafe { GetLastError() } != ERROR_INSUFFICIENT_BUFFER
                || returned as usize <= buffer.len() * size_of::<u64>()
            {
                break None;
            }
            buffer.resize((returned as usize).div_ceil(8), 0);
        };
        let sid = used.and_then(|used| {
            if used < size_of::<TokenUser>() {
                return None;
            }
            let user = unsafe { &*buffer.as_ptr().cast::<TokenUser>() };
            let start = user.user.sid as *const u8;
            if start.is_null() {
                return None;
            }
            let len = sid_len(start)?;
            Some(unsafe { std::slice::from_raw_parts(start, len) }.to_vec())
        });
        unsafe { CloseHandle(token) };
        sid
    }

    /// One allow ACE for the current user, in DWORD-aligned storage.
    fn current_user_dacl(sid: &[u8]) -> Vec<u32> {
        let ace_size = 8 + sid.len();
        let total = 8 + ace_size;
        let mut words = vec![0_u32; total.div_ceil(4)];
        let bytes =
            unsafe { std::slice::from_raw_parts_mut(words.as_mut_ptr().cast::<u8>(), total) };
        bytes[0] = ACL_REVISION;
        bytes[2..4].copy_from_slice(&(total as u16).to_le_bytes());
        bytes[4..6].copy_from_slice(&1_u16.to_le_bytes());
        bytes[8] = ACCESS_ALLOWED_ACE_TYPE;
        bytes[10..12].copy_from_slice(&(ace_size as u16).to_le_bytes());
        bytes[12..16].copy_from_slice(&GENERIC_ALL.to_le_bytes());
        bytes[16..].copy_from_slice(sid);
        words
    }

    /// Replace the inherited DACL on a freshly created token file.
    pub(super) fn restrict_to_current_user(path: &Path) -> bool {
        let Some(sid) = current_user_sid() else {
            return false;
        };
        let dacl = current_user_dacl(&sid);
        let mut name = wide_name(path);
        unsafe {
            SetNamedSecurityInfoW(
                name.as_mut_ptr(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                ptr::null_mut(),
                ptr::null_mut(),
                dacl.as_ptr().cast(),
                ptr::null(),
            ) == ERROR_SUCCESS
        }
    }

    #[cfg(test)]
    pub(super) fn only_current_user_has_access(path: &Path) -> bool {
        #[repr(C)]
        struct AclSizeInformation {
            ace_count: u32,
            _acl_size: u32,
            _free_space: u32,
        }
        const ACL_SIZE_INFORMATION_CLASS: u32 = 2;

        let Some(expected) = current_user_sid() else {
            return false;
        };
        let mut name = wide_name(path);
        let mut dacl: *mut c_void = ptr::null_mut();
        let mut descriptor: *mut c_void = ptr::null_mut();
        if unsafe {
            GetNamedSecurityInfoW(
                name.as_mut_ptr(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION,
                ptr::null_mut(),
                ptr::null_mut(),
                &mut dacl,
                ptr::null_mut(),
                &mut descriptor,
            )
        } != ERROR_SUCCESS
        {
            return false;
        }
        let allowed = unsafe {
            let mut info = AclSizeInformation {
                ace_count: 0,
                _acl_size: 0,
                _free_space: 0,
            };
            if GetAclInformation(
                dacl,
                (&mut info as *mut AclSizeInformation).cast(),
                size_of::<AclSizeInformation>() as u32,
                ACL_SIZE_INFORMATION_CLASS,
            ) == 0
                || info.ace_count != 1
            {
                false
            } else {
                let mut ace: *mut c_void = ptr::null_mut();
                if GetAce(dacl, 0, &mut ace) == 0 {
                    false
                } else {
                    let bytes = ace.cast::<u8>();
                    let mask = ptr::read_unaligned(bytes.add(4).cast::<u32>());
                    let start = bytes.add(8);
                    let len = sid_len(start).unwrap_or(0);
                    // Windows may map GENERIC_ALL to FILE_ALL_ACCESS in a DACL.
                    (mask == GENERIC_ALL || mask == FILE_ALL_ACCESS)
                        && *bytes == ACCESS_ALLOWED_ACE_TYPE
                        && len == expected.len()
                        && std::slice::from_raw_parts(start, len) == expected
                }
            }
        };
        unsafe { LocalFree(descriptor) };
        allowed
    }
}

#[cfg(unix)]
fn create_handshake_file(path: &Path) -> std::io::Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    // Owner-only mode is set at creation, before any token bytes reach disk.
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
}

#[cfg(windows)]
fn create_handshake_file(path: &Path) -> std::io::Result<std::fs::File> {
    // create_new rejects an existing file instead of truncating it.
    let file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)?;
    if !handshake_acl::restrict_to_current_user(path) {
        // An unprotected token must never reach the directory.
        drop(file);
        let _ = std::fs::remove_file(path);
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "cannot restrict the handshake file to the current user",
        ));
    }
    Ok(file)
}

#[cfg(not(any(unix, windows)))]
fn create_handshake_file(path: &Path) -> std::io::Result<std::fs::File> {
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
}

fn write_handshake(path: &Path, handshake: &Value) -> std::io::Result<String> {
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

    let json = serde_json::to_string(handshake).unwrap_or_default();
    let file_name = path.file_name().ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "handshake path has no file name",
        )
    })?;
    // Write beside the destination so the final publication is a same-volume
    // hard link. Readers only ever see the complete file under `path`.
    let temp = path.with_file_name(format!(
        ".{}.{}.{}.tmp",
        file_name.to_string_lossy(),
        std::process::id(),
        NEXT_TEMP.fetch_add(1, Ordering::Relaxed)
    ));
    // Create the temporary file first, so a failed exclusive create cannot
    // delete an occupant this call did not make. Once the create succeeds,
    // cleanup is armed for every later failure.
    let mut file = create_handshake_file(&temp)?;
    let written = file
        .write_all(json.as_bytes())
        .and_then(|()| file.sync_all());
    drop(file);
    // A hard link publishes the complete file and fails without replacing an
    // occupant, unlike a rename on Unix.
    let publish = written.and_then(|()| std::fs::hard_link(&temp, path));
    let _ = std::fs::remove_file(&temp);
    publish?;
    Ok(json)
}

/// Start the bridge only when the process was launched with an explicit live
/// session request. The environment variables carry the handshake file, never
/// a fixed port, so a second process cannot guess the endpoint.
pub(crate) fn start(entity: &Entity<PhotrezApp>, cx: &mut AppContext) {
    let Ok(file) = std::env::var("PHOTREZ_AGENT_BRIDGE_FILE") else {
        return;
    };
    let listener = match TcpListener::bind("127.0.0.1:0") {
        Ok(listener) => listener,
        Err(_) => return,
    };
    let port = match listener.local_addr() {
        Ok(address) => address.port(),
        Err(_) => return,
    };
    let session_id = format!("session-{}", std::process::id());
    let Some(token) = bridge_token() else {
        return;
    };
    let handshake = json!({"session_id": session_id, "token": token, "port": port});
    let written = match write_handshake(Path::new(&file), &handshake) {
        Ok(written) => written,
        Err(error) => {
            eprintln!("photrez: the agent bridge handshake was not published: {error}");
            return;
        }
    };

    let (requests_tx, requests_rx) = channel();
    let cancel = Arc::new(AtomicBool::new(false));
    let thread_cancel = Arc::clone(&cancel);
    let serve_token = token.clone();
    thread::spawn(move || serve(listener, thread_cancel, requests_tx, serve_token));

    let weak: WeakEntity<PhotrezApp> = entity.downgrade();
    let task = cx.spawn(async move |cx| {
        loop {
            cx.background_executor().timer(POLL_INTERVAL).await;
            let Ok(request) = requests_rx.try_recv() else {
                continue;
            };
            let _ = weak.update(cx, |app, cx| app.handle_bridge_request(request, cx));
        }
    });

    #[cfg(debug_assertions)]
    let test_consent = match std::env::var("PHOTREZ_AGENT_BRIDGE_TEST_CONSENT").as_deref() {
        Ok("read") => BridgeConsent::Read,
        Ok("write") => BridgeConsent::ReadWrite,
        _ => BridgeConsent::None,
    };
    #[cfg(not(debug_assertions))]
    let test_consent = BridgeConsent::None;

    let bridge = Bridge {
        session_id,
        token,
        consent: test_consent,
        consent_expires: if test_consent == BridgeConsent::None {
            None
        } else if cfg!(debug_assertions)
            && std::env::var("PHOTREZ_AGENT_BRIDGE_TEST_CONSENT_EXPIRED").is_ok()
        {
            Some(Instant::now())
        } else {
            Some(Instant::now() + CONSENT_LIFETIME)
        },
        consent_generation: 0,
        consent_redraw: None,
        cancel,
        handshake: Some(HandshakeFile {
            path: PathBuf::from(&file),
            written,
        }),
        state_doc_id: None,
        state_generation: 0,
        state_version: 0,
        document_instance_generation: 0,
    };
    entity.update(cx, |app, cx| {
        app.install_bridge(task, bridge, cx);
    });
}

impl PhotrezApp {
    fn install_bridge(&mut self, task: gpui_kit::Task<()>, bridge: Bridge, cx: &mut AppContext) {
        let needs_dialog = bridge.consent == BridgeConsent::None;
        self.bridge_task = Some(task);
        self.bridge = Some(bridge);
        if needs_dialog {
            self.state.update(cx, |state, cx| {
                state.active_dialog = Some(crate::state::DialogId::AgentConsent);
                cx.notify();
            });
        }
    }

    pub(crate) fn bridge_consent(&self) -> BridgeConsent {
        self.bridge
            .as_ref()
            .filter(|bridge| bridge.consent_expires.is_none_or(|at| Instant::now() < at))
            .map(|bridge| bridge.consent)
            .unwrap_or(BridgeConsent::None)
    }

    pub(crate) fn bridge_consent_expired(&self) -> bool {
        self.bridge.as_ref().is_some_and(consent_expired)
    }

    /// Arm one redraw for the active grant's deadline. Render calls this each
    /// frame; a grant keeps a single task, and a renew or revoke drops it so a
    /// stale timer cannot repaint a later grant.
    pub(crate) fn maybe_schedule_consent_redraw(&mut self, cx: &mut Context<Self>) {
        let Some((generation, deadline)) = consent_redraw_deadline(self.bridge.as_ref()) else {
            if let Some(bridge) = self.bridge.as_mut() {
                bridge.consent_redraw = None;
            }
            return;
        };
        if self
            .bridge
            .as_ref()
            .and_then(|bridge| bridge.consent_redraw.as_ref())
            .is_some()
        {
            return;
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        let task = cx.spawn(async move |weak, cx| {
            cx.background_executor().timer(remaining).await;
            let _ = weak.update(cx, |app, cx| {
                let current = app.bridge.as_ref();
                if current.is_some_and(|bridge| {
                    bridge.consent_generation == generation
                        && bridge.consent_expires == Some(deadline)
                }) {
                    cx.notify();
                }
            });
        });
        if let Some(bridge) = self.bridge.as_mut() {
            bridge.consent_redraw = Some(task);
        }
    }

    fn renew_consent(&mut self, consent: BridgeConsent) {
        if let Some(bridge) = self.bridge.as_mut() {
            bridge.consent = consent;
            bridge.consent_expires = Some(Instant::now() + CONSENT_LIFETIME);
            bridge.consent_generation = bridge.consent_generation.wrapping_add(1);
            bridge.consent_redraw = None;
        }
    }

    pub(crate) fn allow_bridge_read(&mut self, cx: &mut Context<Self>) {
        self.renew_consent(BridgeConsent::Read);
        // Granting returns the user to the canvas; the non-modal Revoke bar
        // stays available from the workspace shell.
        self.close_active_dialog(cx);
        cx.notify();
    }

    pub(crate) fn allow_bridge_write(&mut self, cx: &mut Context<Self>) {
        self.renew_consent(BridgeConsent::ReadWrite);
        self.close_active_dialog(cx);
        cx.notify();
    }

    pub(crate) fn deny_bridge(&mut self, cx: &mut Context<Self>) {
        self.revoke_bridge(cx);
    }

    pub(crate) fn revoke_bridge(&mut self, cx: &mut Context<Self>) {
        if let Some(bridge) = self.bridge.take() {
            bridge.cancel.store(true, Ordering::Relaxed);
        }
        self.bridge_task.take();
        self.close_active_dialog(cx);
        cx.notify();
    }

    fn authorize(&self, request: &BridgeRequest, write: bool) -> Result<(), Value> {
        let Some(bridge) = self.bridge.as_ref() else {
            return Err(error("session_unknown", "No live bridge session is active"));
        };
        if request.session_id != bridge.session_id {
            return Err(error("session_unknown", "The session id does not match"));
        }
        if request.token != bridge.token {
            return Err(error("token_rejected", "The session token does not match"));
        }
        if bridge.consent == BridgeConsent::None {
            return Err(error(
                "consent_required",
                "The editor has not granted consent",
            ));
        }
        if consent_expired(bridge) {
            return Err(error("consent_expired", "The consent grant has expired"));
        }
        if write && bridge.consent != BridgeConsent::ReadWrite {
            return Err(error("consent_required", "Write consent was not granted"));
        }
        Ok(())
    }

    /// The bridge dispatches undo and redo through `step_history`, which moves
    /// the core cursor only. Editor-only sources (a live transform drag, the
    /// crop tool's mini history) are unreachable from the bridge, so a snapshot
    /// must not advertise them as available commands.
    fn ui_history_availability(
        history_enabled: bool,
        text_edit_open: bool,
        cursor: Option<(u64, usize)>,
    ) -> (bool, bool) {
        if !history_enabled || text_edit_open {
            return (false, false);
        }
        Self::core_history_availability(cursor)
    }

    fn text_edit_layer_matches(open_layer_id: Option<&str>, layer_id: &str) -> bool {
        open_layer_id == Some(layer_id)
    }

    /// Undo and redo stay unavailable while an inline text edit is open: the
    /// edit owns the visible state, and a history step would move it underneath.
    fn history_text_edit_error(text_edit_open: bool) -> Option<Value> {
        text_edit_open.then(|| {
            error(
                "text_edit_open",
                "undo and redo are unavailable while a text edit is open",
            )
        })
    }

    fn core_history_availability(cursor: Option<(u64, usize)>) -> (bool, bool) {
        let Some((cursor, entries)) = cursor else {
            return (false, false);
        };
        let cursor = cursor as usize;
        (cursor > 0, cursor < entries)
    }

    /// Whether an undo/redo can move the core cursor in the requested direction.
    /// A no-op `step_history` still advances the version in core, so dispatching
    /// one would discard the pending canvas refresh as stale and leave the
    /// display frozen at the old history position.
    fn core_history_can_step(cursor: Option<(u64, usize)>, undo: bool) -> bool {
        let (can_undo, can_redo) = Self::core_history_availability(cursor);
        if undo { can_undo } else { can_redo }
    }

    fn ui_snapshot(&self, cx: &Context<Self>) -> Result<Value, Value> {
        if !self.a11y_active {
            return Err(error(
                "ui_unavailable",
                "No assistive technology is connected to the editor window",
            ));
        }
        let (captured_doc, raw) = self.a11y_snapshot.as_ref().ok_or_else(|| {
            error(
                "ui_unavailable",
                "The accessibility tree has not been captured for this frame",
            )
        })?;
        let tree: Value = serde_json::from_str(raw).map_err(|_| {
            error(
                "ui_unavailable",
                "The captured accessibility tree is not valid JSON",
            )
        })?;
        let nodes = tree
            .get("nodes")
            .and_then(Value::as_object)
            .ok_or_else(|| error("ui_unavailable", "The accessibility tree has no nodes"))?;
        let focus = tree.get("gpui_focus").cloned();
        let mut controls = Vec::new();
        for (id, node) in nodes.iter() {
            let aria = node.get("aria");
            let role = aria
                .and_then(|value| value.get("role"))
                .and_then(Value::as_str)
                .unwrap_or("unknown");
            let label = aria
                .and_then(|value| value.get("label"))
                .and_then(Value::as_str)
                .map(str::to_owned);
            let enabled = control_enabled(node);
            controls.push(json!({
                "id": id,
                "role": role,
                "label": label,
                "enabled": enabled,
                "bounds": Value::Null,
            }));
        }
        if controls.is_empty() {
            return Err(error(
                "ui_unavailable",
                "The accessibility tree contains no controls",
            ));
        }
        let (doc_id, active_layer_id, selection_key) = {
            let state = self.state.read(cx);
            let doc_id = self
                .active_document
                .as_ref()
                .map(|document| document.doc_id.clone());
            let layer_ids: Vec<String> = doc_id
                .as_ref()
                .and_then(|id| self.sessions.get(id))
                .and_then(|session| session.loaded_document().content_snapshot())
                .map(|content| {
                    content
                        .layers
                        .iter()
                        .map(|layer| layer.id.clone())
                        .collect()
                })
                .unwrap_or_default();
            let active_layer_id = state
                .paint_target_core_id
                .clone()
                .or_else(|| {
                    state
                        .layers
                        .iter()
                        .find(|row| row.id == state.selected_layer)
                        .and_then(|row| row.core_id.clone())
                })
                .filter(|id| layer_ids.contains(id));
            let selection_key = (state.selected_layer, state.paint_target_core_id.clone());
            (doc_id, active_layer_id, selection_key)
        };
        // The snapshot must match the active id, its loaded-instance
        // generation, and the selection it was painted with. A same-id
        // replacement is not the same document instance, and a tree
        // painted for another layer must not be served beside this id.
        let instance_generation = self
            .bridge
            .as_ref()
            .map_or(0, |bridge| bridge.document_instance_generation);
        let current_instance = doc_id
            .as_ref()
            .map(|id| (id.clone(), instance_generation, selection_key.clone()));
        if captured_doc.as_ref() != current_instance.as_ref() {
            return Err(error(
                "ui_unavailable",
                "The captured accessibility tree belongs to another document instance",
            ));
        }
        let text_edit_open = self.state.read(cx).text_edit.is_some();
        let history = if doc_id.is_none() {
            (false, "No document is open")
        } else if self.bridge_consent() != BridgeConsent::ReadWrite {
            (false, "Write consent was not granted")
        } else {
            (true, "")
        };
        let core_cursor = doc_id.as_ref().and_then(|id| {
            self.sessions
                .get(id)
                .and_then(|session| session.loaded_document().registry.history_query(id))
                .map(|query| (query.cursor, query.entries.len()))
        });
        let (can_undo, can_redo) =
            Self::ui_history_availability(history.0, text_edit_open, core_cursor);
        let visibility = if doc_id.is_none() {
            (false, "No document is open")
        } else if self.bridge_consent() != BridgeConsent::ReadWrite {
            (false, "Write consent was not granted")
        } else if active_layer_id.is_none() {
            (false, "No layer is selected")
        } else {
            (true, "")
        };
        let undo_reason = if !history.0 {
            history.1
        } else if text_edit_open {
            "Undo and redo are unavailable while a text edit is open"
        } else if can_undo {
            ""
        } else {
            "Nothing to undo"
        };
        let redo_reason = if !history.0 {
            history.1
        } else if text_edit_open {
            "Undo and redo are unavailable while a text edit is open"
        } else if can_redo {
            ""
        } else {
            "Nothing to redo"
        };
        let selection = if doc_id.is_none() {
            (false, "No document is open")
        } else if self.bridge_consent() != BridgeConsent::ReadWrite {
            (false, "Write consent was not granted")
        } else {
            (true, "")
        };
        // Request handling refuses rasterization for the layer a text edit has
        // open, so the advertised enablement must refuse it too.
        let text_edit_layer = self
            .state
            .read(cx)
            .text_edit
            .as_ref()
            .map(|session| session.layer_id.clone());
        // Dispatch accepts only a shape or text layer, so advertising it for a
        // raster layer would promise a request that always reports no change.
        let active_layer_type = doc_id.as_ref().and_then(|id| {
            self.sessions
                .get(id)
                .and_then(|session| session.loaded_document().content_snapshot())
                .and_then(|content| {
                    content
                        .layers
                        .iter()
                        .find(|layer| Some(layer.id.as_str()) == active_layer_id.as_deref())
                        .map(|layer| layer.layer_type.clone())
                })
        });
        let rasterize = if !visibility.0 {
            visibility
        } else if !matches!(active_layer_type, Some(LayerType::Shape | LayerType::Text)) {
            (false, "Only a shape or text layer can be rasterized")
        } else if text_edit_layer
            .as_deref()
            .is_some_and(|editing| active_layer_id.as_deref() == Some(editing))
        {
            (false, "Finish or cancel the text edit, then retry.")
        } else {
            (true, "")
        };
        let viewport_state = if doc_id.is_none() {
            (false, "No document is open")
        } else if self.effective_camera().is_none() || self.viewport_size().is_none() {
            (false, "Viewport is unavailable")
        } else {
            (true, "")
        };
        let viewport_write = if doc_id.is_none() {
            (false, "No document is open")
        } else if self.bridge_consent() != BridgeConsent::ReadWrite {
            (false, "Write consent was not granted")
        } else {
            viewport_state
        };
        let (enablement, available, unavailable) = command_enablement(&[
            ("set_layer_visibility", visibility.0, visibility.1),
            ("set_layer_opacity", visibility.0, visibility.1),
            ("rename_layer", visibility.0, visibility.1),
            ("set_layer_locked", visibility.0, visibility.1),
            ("set_layer_blend_mode", visibility.0, visibility.1),
            ("reorder_layer", visibility.0, visibility.1),
            ("transform_layer", visibility.0, visibility.1),
            ("set_layer_adjustment", visibility.0, visibility.1),
            ("clear_layer_adjustment", visibility.0, visibility.1),
            ("rasterize_layer", rasterize.0, rasterize.1),
            ("resize_canvas", selection.0, selection.1),
            ("crop_canvas", selection.0, selection.1),
            ("apply_crop", selection.0, selection.1),
            ("viewport_state", viewport_state.0, viewport_state.1),
            ("set_zoom", viewport_write.0, viewport_write.1),
            ("fit_to_screen", viewport_write.0, viewport_write.1),
            ("select_all", selection.0, selection.1),
            ("clear_selection", selection.0, selection.1),
            ("set_selection", selection.0, selection.1),
            ("invert_selection", selection.0, selection.1),
            ("undo", can_undo, undo_reason),
            ("redo", can_redo, redo_reason),
        ]);
        Ok(json!({
            "ok": true,
            "result": {
                "controls": controls,
                "focus": focus,
                "command_availability": json!({"undo": can_undo, "redo": can_redo}),
                "command_enablement": enablement,
                "available_commands": available,
                "unavailable_commands": unavailable,
                "active_document_id": doc_id.map(Value::String).unwrap_or(Value::Null),
                "active_layer_id": active_layer_id.map(Value::String).unwrap_or(Value::Null),
                "a11y_active": self.a11y_active,
                "bounds_available": false,
                "bounds_note": "The debug accessibility tree does not serialize control rectangles; bounds stay null until a bounds-bearing source exists.",
            },
        }))
    }

    fn active_core(&self, include_pixels: bool) -> Result<ActiveCore, Value> {
        let doc_id = self
            .active_document
            .as_ref()
            .map(|document| document.doc_id.clone())
            .ok_or_else(|| error("no_document", "No document is open"))?;
        let session = self
            .sessions
            .get(&doc_id)
            .ok_or_else(|| error("session_unknown", "The active session is missing"))?;
        let loaded = session.loaded_document();
        let version = loaded.registry.get_history_version(&doc_id).unwrap_or(0);
        let content = loaded.content_snapshot().ok_or_else(|| {
            error(
                "internal_error",
                "The canonical document content is missing",
            )
        })?;
        let layers: Vec<Value> = content
            .layers
            .iter()
            .map(|layer| {
                json!({
                    "layer_id": layer.id,
                    "name": layer.name,
                    "visible": layer.visible,
                    "opacity": layer.opacity,
                    "locked": layer.locked,
                    "blend_mode": layer.blend_mode,
                    "transform": layer.transform,
                    "layer_type": layer.layer_type,
                    "basic_adjustment": layer.basic_adjustment,
                    "has_adjustments": layer.has_adjustments,
                })
            })
            .collect();
        Ok((
            doc_id,
            version,
            session.is_dirty(),
            layers,
            content.selection.clone(),
            (content.width, content.height),
            if include_pixels {
                render_bytes(loaded)
            } else {
                Vec::new()
            },
        ))
    }

    /// Core has already accepted the edit; a failed visual refresh must not
    /// rewrite the bridge result or the document version.
    fn refresh_bridge_ui(&mut self, cx: &mut Context<Self>) {
        self.project_layers(cx);
        if let Err(error) = self.refresh_after_edit(cx) {
            self.set_status_error(Some(format!("Live edit refresh failed: {error}")), cx);
        }
        cx.notify();
    }

    fn check_version(&self, expected: Option<u64>, actual: u64) -> Result<(), Value> {
        let Some(expected) = expected else {
            return Err(error("invalid_input", "expected_version is required"));
        };
        if expected != actual {
            return Err(error(
                "version_conflict",
                "The document changed since it was read",
            ));
        }
        Ok(())
    }

    fn apply_layer_command(
        &mut self,
        doc_id: &str,
        version: u64,
        unchanged: bool,
        command: Command,
        cx: &mut Context<Self>,
    ) -> Value {
        if unchanged {
            return json!({"ok": true, "result": {"changed": false, "document_version": version}});
        }
        if is_selection_only_command(&command) {
            // Selection is engine-local UI state. The shared seam applies it
            // without a history marker, matching the editor's selection path.
            if let Err(message) = self.apply_core_command(doc_id, command, false, cx) {
                return error(
                    "internal_error",
                    &format!("The core refused the command: {message}"),
                );
            }
            cx.notify();
            return json!({"ok": true, "result": {"changed": true, "document_version": version + 1}});
        }
        let envelope = CommandEnvelope {
            contract_version: CONTRACT_VERSION,
            expected_version: Some(version),
            command,
        };
        let applied = self
            .sessions
            .get_mut(doc_id)
            .and_then(|session| {
                session
                    .loaded_document_mut()
                    .registry
                    .apply_command(doc_id, envelope)
                    .ok()
            })
            .is_some();
        if !applied {
            return error("internal_error", "The core refused the command");
        }
        let _ = self.sessions.mark_history_dirty(doc_id);
        self.refresh_bridge_ui(cx);
        json!({"ok": true, "result": {"changed": true, "document_version": version + 1}})
    }

    pub(crate) fn handle_bridge_request(
        &mut self,
        request: BridgeRequest,
        cx: &mut Context<Self>,
    ) -> Value {
        let method = request.method.clone();
        let params = request.params.clone();
        let write = matches!(
            method.as_str(),
            "set_layer_visibility"
                | "set-layer-visibility"
                | "undo"
                | "redo"
                | "set_layer_opacity"
                | "set-layer-opacity"
                | "rename_layer"
                | "rename-layer"
                | "set_layer_locked"
                | "set-layer-locked"
                | "set_layer_blend_mode"
                | "set-layer-blend-mode"
                | "reorder_layer"
                | "reorder-layer"
                | "transform_layer"
                | "transform-layer"
                | "set_layer_adjustment"
                | "set-layer-adjustment"
                | "clear_layer_adjustment"
                | "clear-layer-adjustment"
                | "rasterize_layer"
                | "rasterize-layer"
                | "resize_canvas"
                | "resize-canvas"
                | "crop_canvas"
                | "crop-canvas"
                | "apply_crop"
                | "apply-crop"
                | "select_all"
                | "select-all"
                | "clear_selection"
                | "clear-selection"
                | "set_selection"
                | "set-selection"
                | "invert_selection"
                | "invert-selection"
                | "set_zoom"
                | "set-zoom"
                | "fit_to_screen"
                | "fit-to-screen"
        );
        let outcome = match self.authorize(&request, write) {
            Ok(()) => self.execute_bridge_request(&method, &params, write, cx),
            Err(value) => value,
        };
        respond(request.reply, outcome.clone());
        outcome
    }

    fn execute_bridge_request(
        &mut self,
        method: &str,
        params: &Value,
        write: bool,
        cx: &mut Context<Self>,
    ) -> Value {
        if matches!(method, "ui_snapshot" | "ui-snapshot") {
            return match self.ui_snapshot(cx) {
                Ok(value) => value,
                Err(value) => value,
            };
        }
        let (doc_id, version, dirty, layers, selection, (doc_w, doc_h), render_bytes) =
            match self.active_core(wants_render_bytes(method)) {
                Ok(value) => value,
                Err(value) => return value,
            };
        if write {
            let (bound, generation) = self
                .bridge
                .as_ref()
                .map(|bridge| (bridge.state_doc_id.as_deref(), bridge.state_generation))
                .unwrap_or((None, 0));
            let state_version = self
                .bridge
                .as_ref()
                .map(|bridge| bridge.state_version)
                .unwrap_or(0);
            if let Some(value) =
                write_binding_error(bound, params, &doc_id, generation, state_version)
            {
                return value;
            }
        }
        let expected = params.get("expected_version").and_then(Value::as_u64);
        match method {
            "state" => {
                let generation = if let Some(bridge) = self.bridge.as_mut() {
                    bridge.state_generation = bridge.state_generation.wrapping_add(1);
                    bridge.state_doc_id = Some(doc_id.clone());
                    bridge.state_version = version;
                    bridge.state_generation
                } else {
                    0
                };
                let layers = state_layers_in_radians(&layers);
                let selection = state_selection_in_radians(&selection);
                json!({
                    "ok": true,
                    "result": {
                        "binding": ordered_state_binding(&doc_id, version, generation),
                        "document_id": doc_id,
                        "document_version": version,
                        "dirty": dirty,
                        "layers": layers,
                        "selection": selection,
                        "dimensions": {"width": doc_w, "height": doc_h},
                        "render_bytes": render_bytes,
                        "session_generation": generation,
                        "viewport": viewport_value(self),
                    },
                })
            }
            "set_layer_visibility" | "set-layer-visibility" => {
                if let Err(value) = self.check_version(expected, version) {
                    return value;
                }
                let Some(layer_id) = params.get("layer_id").and_then(Value::as_str) else {
                    return error("invalid_input", "layer_id is required");
                };
                let Some(visible) = params.get("visible").and_then(Value::as_bool) else {
                    return error("invalid_input", "visible must be a boolean");
                };
                let Some(layer) = layer_by_id(&layers, layer_id) else {
                    return error("unknown_layer", "No layer with that id is open");
                };
                self.apply_layer_command(
                    &doc_id,
                    version,
                    visibility_is_unchanged(layer, visible),
                    Command::SetLayersVisible {
                        ids: vec![layer_id.to_owned()],
                        visible,
                    },
                    cx,
                )
            }
            "set_layer_opacity" | "set-layer-opacity" => {
                if let Err(value) = self.check_version(expected, version) {
                    return value;
                }
                let Some(layer_id) = params.get("layer_id").and_then(Value::as_str) else {
                    return error("invalid_input", "layer_id is required");
                };
                let Some(opacity) = params.get("opacity").and_then(Value::as_f64) else {
                    return error("invalid_input", "opacity must be a number");
                };
                if !opacity.is_finite() || !(0.0..=1.0).contains(&opacity) {
                    return error("invalid_input", "opacity must be between 0 and 1");
                }
                let Some(layer) = layer_by_id(&layers, layer_id) else {
                    return error("unknown_layer", "No layer with that id is open");
                };
                let unchanged = layer["opacity"]
                    .as_f64()
                    .is_some_and(|current| (current - opacity).abs() < f64::EPSILON);
                if !unchanged {
                    // An open opacity drag still holds the pre-write value;
                    // cancelling it keeps the live edit on release.
                    self.cancel_opacity_drag_for(layer_id, cx);
                    // A brightness preview captured the pre-write stack, so
                    // its composite is stale even though that drag stays.
                    self.invalidate_slider_preview_for(layer_id, cx);
                }
                self.apply_layer_command(
                    &doc_id,
                    version,
                    unchanged,
                    Command::SetOpacity {
                        id: layer_id.to_owned(),
                        opacity,
                    },
                    cx,
                )
            }
            "rename_layer" | "rename-layer" => {
                if let Err(value) = self.check_version(expected, version) {
                    return value;
                }
                let Some(layer_id) = params.get("layer_id").and_then(Value::as_str) else {
                    return error("invalid_input", "layer_id is required");
                };
                let Some(name) = params.get("name").and_then(Value::as_str) else {
                    return error("invalid_input", "name is required");
                };
                if name.is_empty() {
                    return error("invalid_input", "name must not be empty");
                }
                let Some(layer) = layer_by_id(&layers, layer_id) else {
                    return error("unknown_layer", "No layer with that id is open");
                };
                // Core's Rename clears the Background flag and its position and
                // rotation locks even when the name matches, so a same-name
                // rename is only a no-op for an ordinary layer.
                let is_background = self
                    .sessions
                    .get(&doc_id)
                    .and_then(|session| session.loaded_document().content_snapshot())
                    .and_then(|content| {
                        content
                            .layers
                            .iter()
                            .find(|candidate| candidate.id == layer_id)
                            .map(|candidate| candidate.is_background == Some(true))
                    })
                    .unwrap_or(false);
                let unchanged = rename_is_unchanged(layer, name, is_background);
                if !unchanged
                    && let Some(content) = self
                        .sessions
                        .get(&doc_id)
                        .and_then(|session| session.loaded_document().content_snapshot())
                    && !rename_metadata_fits(content, layer_id, name)
                {
                    return error(
                        "resource_limit",
                        "renaming would exceed the document metadata limit; use a shorter name",
                    );
                }
                self.apply_layer_command(
                    &doc_id,
                    version,
                    unchanged,
                    Command::Rename {
                        id: layer_id.to_owned(),
                        name: name.to_owned(),
                    },
                    cx,
                )
            }
            "set_layer_locked" | "set-layer-locked" => {
                if let Err(value) = self.check_version(expected, version) {
                    return value;
                }
                let Some(layer_id) = params.get("layer_id").and_then(Value::as_str) else {
                    return error("invalid_input", "layer_id is required");
                };
                let Some(locked) = params.get("locked").and_then(Value::as_bool) else {
                    return error("invalid_input", "locked must be a boolean");
                };
                let Some(layer) = layer_by_id(&layers, layer_id) else {
                    return error("unknown_layer", "No layer with that id is open");
                };
                let unchanged = layer["locked"].as_bool() == Some(locked);
                self.apply_layer_command(
                    &doc_id,
                    version,
                    unchanged,
                    Command::SetLocked {
                        id: layer_id.to_owned(),
                        kind: LockKind::Base,
                        locked,
                    },
                    cx,
                )
            }
            "set_layer_blend_mode" | "set-layer-blend-mode" => {
                if let Err(value) = self.check_version(expected, version) {
                    return value;
                }
                let Some(layer_id) = params.get("layer_id").and_then(Value::as_str) else {
                    return error("invalid_input", "layer_id is required");
                };
                let Some(mode) = params.get("mode").and_then(Value::as_str) else {
                    return error("invalid_input", "mode is required");
                };
                let Ok(parsed) = serde_json::from_value::<BlendMode>(json!(mode)) else {
                    return error("invalid_input", "mode is not a supported blend mode");
                };
                let Some(layer) = layer_by_id(&layers, layer_id) else {
                    return error("unknown_layer", "No layer with that id is open");
                };
                let unchanged = layer["blend_mode"] == mode;
                self.apply_layer_command(
                    &doc_id,
                    version,
                    unchanged,
                    Command::SetBlendMode {
                        id: layer_id.to_owned(),
                        mode: parsed,
                    },
                    cx,
                )
            }
            "reorder_layer" | "reorder-layer" => {
                if let Err(value) = self.check_version(expected, version) {
                    return value;
                }
                let Some(layer_id) = params.get("layer_id").and_then(Value::as_str) else {
                    return error("invalid_input", "layer_id is required");
                };
                let Some(to) = params.get("to").and_then(Value::as_u64) else {
                    return error("invalid_input", "to must be a non-negative integer");
                };
                if to >= layers.len() as u64 {
                    return error("invalid_input", "to is outside the layer stack");
                }
                let Some(index) = layers
                    .iter()
                    .position(|layer| layer["layer_id"] == layer_id)
                else {
                    return error("unknown_layer", "No layer with that id is open");
                };
                let current: Vec<&str> = layers
                    .iter()
                    .filter_map(|layer| layer["layer_id"].as_str())
                    .collect();
                let background_id = self
                    .sessions
                    .get(&doc_id)
                    .and_then(|session| session.loaded_document().content_snapshot())
                    .and_then(|content| {
                        content
                            .layers
                            .iter()
                            .find(|layer| layer.is_background == Some(true))
                            .map(|layer| layer.id.clone())
                    });
                let Some(projected) =
                    projected_reorder_order(&layers, index, to as usize, background_id.as_deref())
                else {
                    return error(
                        "invalid_input",
                        "reorder_layer: the Background is pinned to the bottom and cannot be reordered",
                    );
                };
                let unchanged = current == projected;
                self.apply_layer_command(
                    &doc_id,
                    version,
                    unchanged,
                    Command::Reorder {
                        id: layer_id.to_owned(),
                        to: to as usize,
                    },
                    cx,
                )
            }
            "set_layer_adjustment" | "set-layer-adjustment" => {
                if let Err(value) = self.check_version(expected, version) {
                    return value;
                }
                let Some(layer_id) = params.get("layer_id").and_then(Value::as_str) else {
                    return error("invalid_input", "layer_id is required");
                };
                let num = |key: &str| -> Option<f64> {
                    params
                        .get(key)
                        .and_then(Value::as_f64)
                        .filter(|v| v.is_finite())
                };
                let (Some(brightness), Some(contrast), Some(saturation)) =
                    (num("brightness"), num("contrast"), num("saturation"))
                else {
                    return error(
                        "invalid_input",
                        "brightness, contrast, and saturation must be finite numbers",
                    );
                };
                let Some(layer) = layer_by_id(&layers, layer_id) else {
                    return error("unknown_layer", "No layer with that id is open");
                };
                let adjustment = normalized_adjustment(brightness, contrast, saturation);
                // The stored flag must agree with the clamped values. A file
                // can carry a stale flag, and a no-op that only compares the
                // values would leave it set.
                let adjusted = adjustment.brightness != 0.0
                    || adjustment.contrast != 0.0
                    || adjustment.saturation != 0.0;
                let unchanged = layer["basic_adjustment"] == json!(adjustment)
                    && layer["has_adjustments"] == json!(adjusted);
                if !unchanged {
                    self.cancel_adjustment_drag_for(layer_id, cx);
                }
                self.apply_layer_command(
                    &doc_id,
                    version,
                    unchanged,
                    Command::SetAdjustment {
                        id: layer_id.to_owned(),
                        adjustment: Some(adjustment),
                    },
                    cx,
                )
            }
            "clear_layer_adjustment" | "clear-layer-adjustment" => {
                if let Err(value) = self.check_version(expected, version) {
                    return value;
                }
                let Some(layer_id) = params.get("layer_id").and_then(Value::as_str) else {
                    return error("invalid_input", "layer_id is required");
                };
                let Some(layer) = layer_by_id(&layers, layer_id) else {
                    return error("unknown_layer", "No layer with that id is open");
                };
                let unchanged =
                    layer["basic_adjustment"].is_null() && layer["has_adjustments"] == json!(false);
                if !unchanged {
                    self.cancel_adjustment_drag_for(layer_id, cx);
                }
                self.apply_layer_command(
                    &doc_id,
                    version,
                    unchanged,
                    Command::SetAdjustment {
                        id: layer_id.to_owned(),
                        adjustment: None,
                    },
                    cx,
                )
            }
            "rasterize_layer" | "rasterize-layer" => {
                if let Err(value) = self.check_version(expected, version) {
                    return value;
                }
                let Some(layer_id) = params.get("layer_id").and_then(Value::as_str) else {
                    return error("invalid_input", "layer_id is required");
                };
                let Some(layer) = layer_by_id(&layers, layer_id) else {
                    return error("unknown_layer", "No layer with that id is open");
                };
                let open_layer_id = self
                    .state
                    .read(cx)
                    .text_edit
                    .as_ref()
                    .map(|session| session.layer_id.as_str());
                if Self::text_edit_layer_matches(open_layer_id, layer_id) {
                    return error(
                        "text_edit_open",
                        "Finish or cancel the text edit, then retry.",
                    );
                }
                let layer_type = layer["layer_type"].as_str().unwrap_or("");
                if layer_type != "shape" && layer_type != "text" {
                    return json!({"ok": true, "result": {"changed": false, "document_version": version}});
                }
                let rendered = self.sessions.get(&doc_id).and_then(|session| {
                    let content = session.loaded_document().content_snapshot()?;
                    let source = content.layers.iter().find(|l| l.id == layer_id)?;
                    let current_bytes: u64 = content
                        .layers
                        .iter()
                        .filter(|layer| layer.layer_type == LayerType::Raster)
                        .map(|layer| {
                            crate::services::ptz_limits::decoded_rgba_bytes(
                                layer.width as u64,
                                layer.height as u64,
                            )
                            .unwrap_or(0)
                        })
                        .sum();
                    let rendered = match source.layer_type {
                        // Core's compositor paints an empty text layer as a
                        // transparent 1x1 bitmap; rasterizing must match it.
                        LayerType::Text => match source.text_data.as_ref() {
                            Some(data) if data.content.is_empty() => Some((1, 1, vec![0, 0, 0, 0])),
                            Some(data) => photrez_core::render::rasterize_text_preview(
                                data,
                                Some(crate::INTER),
                            ),
                            None => None,
                        },
                        LayerType::Shape => source
                            .shape_params
                            .as_ref()
                            .and_then(photrez_core::render::rasterize_shape_preview),
                        _ => None,
                    };
                    rendered.map(|rendered| (rendered, current_bytes))
                });
                let Some(((width, height, rgba), current_bytes)) = rendered else {
                    return error(
                        "invalid_input",
                        "The layer's content cannot be rendered to pixels",
                    );
                };
                // Same decoded-budget preflight as the headless path: the
                // new bitmap must fit the loader's per-document limit.
                if let Err(message) = rasterize_decoded_total(current_bytes, width, height) {
                    return error("resource_limit", &message);
                }
                self.apply_layer_command(
                    &doc_id,
                    version,
                    false,
                    Command::RasterizeLayer {
                        id: layer_id.to_owned(),
                        pixels: Some(photrez_core::protocol::RasterizePixels {
                            width: f64::from(width),
                            height: f64::from(height),
                            rgba,
                        }),
                    },
                    cx,
                )
            }
            "resize_canvas" | "resize-canvas" => {
                if let Err(value) = self.check_version(expected, version) {
                    return value;
                }
                let num = |key: &str| -> Option<f64> {
                    params
                        .get(key)
                        .and_then(Value::as_f64)
                        .filter(|v| v.is_finite())
                };
                let (Some(width), Some(height)) = (num("width"), num("height")) else {
                    return error("invalid_input", "width and height must be finite numbers");
                };
                let limit = crate::services::ptz_limits::MAX_LAYER_DIMENSION as f64;
                if width < 1.0 || height < 1.0 || width > limit || height > limit {
                    return error("invalid_input", "dimensions must be within the layer limit");
                }
                if !integral_pixel_dimensions(width, height) {
                    return error("invalid_input", "width and height must be whole pixels");
                }
                let unchanged =
                    (doc_w - width).abs() < f64::EPSILON && (doc_h - height).abs() < f64::EPSILON;
                self.apply_layer_command(
                    &doc_id,
                    version,
                    unchanged,
                    Command::ResizeCanvas { width, height },
                    cx,
                )
            }
            "crop_canvas" | "crop-canvas" => {
                if let Err(value) = self.check_version(expected, version) {
                    return value;
                }
                let Some((x, y, width, height)) = crop_params(params) else {
                    return error(
                        "invalid_input",
                        "crop needs finite values and a positive size",
                    );
                };
                if !crop_size_within_limit(width, height) {
                    return error("invalid_input", "crop size must be within the layer limit");
                }
                if !integral_pixel_dimensions(width, height) {
                    return error("invalid_input", "crop size must be whole pixels");
                }
                let unchanged = crop_canvas_is_unchanged(
                    x,
                    y,
                    width,
                    height,
                    doc_w,
                    doc_h,
                    selection.is_some(),
                );
                let result = self.apply_layer_command(
                    &doc_id,
                    version,
                    unchanged,
                    Command::CropCanvas {
                        width,
                        height,
                        x,
                        y,
                    },
                    cx,
                );
                if !unchanged && result["ok"] == json!(true) {
                    self.invalidate_crop_frame(cx);
                }
                result
            }
            "apply_crop" | "apply-crop" => {
                if let Err(value) = self.check_version(expected, version) {
                    return value;
                }
                // An unknown key would be ignored while its intended
                // effect falls back to a default (a misspelled
                // delete_cropped_pixel silently discards pixels).
                {
                    const APPLY_CROP_PARAMS: &[&str] = &[
                        "x",
                        "y",
                        "width",
                        "height",
                        "rotation",
                        "target_width",
                        "target_height",
                        "delete_cropped_pixels",
                        "fill_background",
                        "expected_version",
                        // Binding fields the live client injects into every
                        // write (document_id/session_generation pair with
                        // expected_version; document_version is accepted for
                        // symmetry with the state binding shape).
                        "document_id",
                        "document_version",
                        "session_generation",
                    ];
                    let mut unknown: Vec<&str> = params
                        .as_object()
                        .map(|object| {
                            object
                                .keys()
                                .map(String::as_str)
                                .filter(|key| !APPLY_CROP_PARAMS.contains(key))
                                .collect()
                        })
                        .unwrap_or_default();
                    if !unknown.is_empty() {
                        unknown.sort_unstable();
                        return error(
                            "invalid_input",
                            &format!("unknown apply_crop parameter(s): {}", unknown.join(", ")),
                        );
                    }
                }
                let Some((x, y, width, height)) = crop_params(params) else {
                    return error(
                        "invalid_input",
                        "crop needs finite values and a positive size",
                    );
                };
                if !integral_pixel_dimensions(width, height) {
                    return error("invalid_input", "crop size must be whole pixels");
                }
                let delete_cropped_pixels = match delete_cropped_pixels_param(params) {
                    Ok(value) => value,
                    Err(value) => return value,
                };
                // Explicit options are validated and forwarded; absent ones
                // keep the rectangle-only crop instead of applying a different
                // crop than the caller asked for.
                let crop = match live_crop_options(params) {
                    Ok(value) => value,
                    Err(value) => return value,
                };
                // Same budgets as the headless adapter: the loader would refuse
                // an over-limit stack, so refuse it before core mutates.
                if let Err(value) = photrez_storage::crop_limits::validate_crop_output_size(
                    width,
                    height,
                    crop.target_width,
                    crop.target_height,
                    "apply_crop",
                )
                .map_err(operation_error)
                {
                    return value;
                }
                let Some(content) = self
                    .sessions
                    .get(&doc_id)
                    .and_then(|session| session.loaded_document().content_snapshot())
                else {
                    return error(
                        "internal_error",
                        "The canonical document content is missing",
                    );
                };
                let adds_background = crop.fill_background.is_some()
                    && !content
                        .layers
                        .iter()
                        .any(|layer| layer.is_background == Some(true));
                if let Err(value) = photrez_storage::crop_limits::validate_crop_layer_count(
                    &content.layers,
                    adds_background,
                    "apply_crop",
                )
                .and_then(|()| {
                    photrez_storage::crop_limits::validate_crop_decoded_bytes(
                        &content.layers,
                        crop.fill_background.is_some(),
                        crop.target_width.unwrap_or(width),
                        crop.target_height.unwrap_or(height),
                        "apply_crop",
                    )
                })
                .and_then(|()| {
                    photrez_storage::crop_limits::reject_destructive_parametric_crossings(
                        &content.layers,
                        delete_cropped_pixels,
                        x,
                        y,
                        width,
                        height,
                        crop.rotation.unwrap_or(0.0),
                        crop.target_width,
                        crop.target_height,
                        "apply_crop",
                    )
                })
                .map_err(operation_error)
                {
                    return value;
                }
                if crop.fill_background.is_some()
                    && let Some(background) = content
                        .layers
                        .iter()
                        .find(|layer| layer.is_background == Some(true))
                {
                    if !background.visible || (background.opacity * 255.0).round() == 0.0 {
                        return error(
                            "invalid_input",
                            "fill_background cannot be displayed by the hidden or transparent Background; unhide it or omit fill_background",
                        );
                    }
                    if !delete_cropped_pixels {
                        return error(
                            "invalid_input",
                            "fill_background with delete_cropped_pixels=false would replace the existing Background pixels; set delete_cropped_pixels=true or omit fill_background",
                        );
                    }
                }
                // A fill resets the Background placement to identity; when
                // that Background is the target of an active transform
                // drag, the drag must not survive an accepted crop even at
                // unchanged request coordinates. Computed from the
                // pre-crop snapshot before dispatch borrows the app.
                let fill_resets_dragged = crop.fill_background.is_some()
                    && content
                        .layers
                        .iter()
                        .find(|layer| layer.is_background == Some(true))
                        .is_some_and(|background| {
                            let transform = &background.transform;
                            (transform.x != 0.0
                                || transform.y != 0.0
                                || transform.scale_x != 1.0
                                || transform.scale_y != 1.0
                                || transform.rotation != 0.0
                                || transform.flip_h
                                || transform.flip_v)
                                && self.transform_drag_targets(&background.id)
                        });
                // A fill replaces the Background buffer at the final
                // canvas size even when its placement was already
                // identity; an active stroke captured the old stride.
                let fill_changes_stroke_buffer = crop.fill_background.is_some()
                    && content
                        .layers
                        .iter()
                        .find(|layer| layer.is_background == Some(true))
                        .is_some_and(|background| {
                            self.active_brush_buffer_changed(
                                &background.id,
                                crop.target_width.unwrap_or(width),
                                crop.target_height.unwrap_or(height),
                            )
                        });
                // A full-frame destructive crop can still discard pixels
                // outside the canvas. Let core decide whether it changes data.
                let result = self.apply_layer_command(
                    &doc_id,
                    version,
                    false,
                    Command::ApplyCrop {
                        x,
                        y,
                        width,
                        height,
                        rotation: crop.rotation,
                        target_width: crop.target_width,
                        target_height: crop.target_height,
                        delete_cropped_pixels,
                        fill_background: crop.fill_background,
                    },
                    cx,
                );
                // Only a crop that actually shifts coordinates invalidates
                // pending gestures; an identity crop leaves them valid. A
                // fill also invalidates when it resets a dragged
                // Background's placement to identity, even at unchanged
                // request coordinates.
                let coordinates_changed = x != 0.0
                    || y != 0.0
                    || crop.rotation.unwrap_or(0.0) != 0.0
                    || crop.target_width.unwrap_or(width) != width
                    || crop.target_height.unwrap_or(height) != height
                    || crop.target_width.unwrap_or(width) != doc_w
                    || crop.target_height.unwrap_or(height) != doc_h;
                if result["ok"] == json!(true)
                    && (coordinates_changed || fill_resets_dragged || fill_changes_stroke_buffer)
                {
                    self.invalidate_crop_frame(cx);
                }
                result
            }
            "transform_layer" | "transform-layer" => {
                if let Err(value) = self.check_version(expected, version) {
                    return value;
                }
                let Some(layer_id) = params.get("layer_id").and_then(Value::as_str) else {
                    return error("invalid_input", "layer_id is required");
                };
                let num = |key: &str| -> Option<f64> {
                    params
                        .get(key)
                        .and_then(Value::as_f64)
                        .filter(|v| v.is_finite())
                };
                let (Some(x), Some(y), Some(scale_x), Some(scale_y), Some(rotation)) = (
                    num("x"),
                    num("y"),
                    num("scale_x"),
                    num("scale_y"),
                    num("rotation"),
                ) else {
                    return error(
                        "invalid_input",
                        "x, y, scale_x, scale_y, and rotation must be finite numbers",
                    );
                };
                if scale_x <= 0.0 || scale_y <= 0.0 {
                    return error("invalid_input", "scale_x and scale_y must be positive");
                }
                let Some(rotation) = live_angle_degrees(rotation) else {
                    return error(
                        "invalid_input",
                        "rotation must convert to a finite degree value",
                    );
                };
                let Some(flip_h) = params.get("flip_h").and_then(Value::as_bool) else {
                    return error("invalid_input", "flip_h must be a boolean");
                };
                let Some(flip_v) = params.get("flip_v").and_then(Value::as_bool) else {
                    return error("invalid_input", "flip_v must be a boolean");
                };
                let Some(layer) = layer_by_id(&layers, layer_id) else {
                    return error("unknown_layer", "No layer with that id is open");
                };
                let current = &layer["transform"];
                let same = |key: &str, value: f64| {
                    current[key]
                        .as_f64()
                        .is_some_and(|old| (old - value).abs() < f64::EPSILON)
                };
                let unchanged = same("x", x)
                    && same("y", y)
                    && same("scaleX", scale_x)
                    && same("scaleY", scale_y)
                    && same("rotation", rotation)
                    && current["flipH"].as_bool() == Some(flip_h)
                    && current["flipV"].as_bool() == Some(flip_v);
                if !unchanged {
                    self.cancel_transform_drag(cx);
                }
                self.apply_layer_command(
                    &doc_id,
                    version,
                    unchanged,
                    Command::TransformLayer {
                        id: layer_id.to_owned(),
                        transform: TransformPatch {
                            x,
                            y,
                            scale_x,
                            scale_y,
                            rotation,
                            flip_h: Some(flip_h),
                            flip_v: Some(flip_v),
                        },
                    },
                    cx,
                )
            }
            "viewport_state" | "viewport-state" => {
                let Some(value) = self.effective_camera().map(|_| viewport_value(self)) else {
                    return error("invalid_input", "Viewport is unavailable");
                };
                json!({"ok": true, "result": value})
            }
            "set_zoom" | "set-zoom" => {
                if let Err(value) = self.check_version(expected, version) {
                    return value;
                }
                let Some(requested) = params.get("zoom").and_then(Value::as_f64) else {
                    return error("invalid_input", "zoom must be a number");
                };
                if !requested.is_finite() {
                    return error("invalid_input", "zoom must be finite");
                }
                let Some(before) = self.effective_camera() else {
                    return error("invalid_input", "Viewport is unavailable");
                };
                let clamped = requested.clamp(
                    f64::from(crate::app::NAV_ZOOM_MIN),
                    f64::from(crate::app::NAV_ZOOM_MAX),
                ) as f32;
                let unchanged = (before.zoom - clamped).abs() < f64::EPSILON as f32;
                if !unchanged {
                    self.set_zoom(clamped, cx);
                }
                json!({"ok": true, "result": {"changed": !unchanged, "document_version": version}})
            }
            "fit_to_screen" | "fit-to-screen" => {
                if let Err(value) = self.check_version(expected, version) {
                    return value;
                }
                let Some(before) = self.effective_camera() else {
                    return error("invalid_input", "Viewport is unavailable");
                };
                let Some((viewport_w, viewport_h)) = self.viewport_size() else {
                    return error("invalid_input", "Viewport is unavailable");
                };
                let Some(target) = crate::display::canvas_bridge::Camera::fit(
                    viewport_w,
                    viewport_h,
                    doc_w as f32,
                    doc_h as f32,
                ) else {
                    return error("invalid_input", "Viewport is unavailable");
                };
                let unchanged = (before.x - target.x).abs() < f64::EPSILON as f32
                    && (before.y - target.y).abs() < f64::EPSILON as f32
                    && (before.zoom - target.zoom).abs() < f64::EPSILON as f32;
                if !unchanged {
                    self.set_camera(target, cx);
                }
                json!({"ok": true, "result": {"changed": !unchanged, "document_version": version}})
            }
            "select_all" | "select-all" => {
                if let Err(value) = self.check_version(expected, version) {
                    return value;
                }
                let full = selection.as_ref().is_some_and(|s| {
                    s.x == 0.0
                        && s.y == 0.0
                        && s.angle == 0.0
                        && s.inverted != Some(true)
                        && matches!(
                            s.shape,
                            None | Some(photrez_core::document::content::SelectionShape::Rect)
                        )
                        && (s.width - doc_w).abs() < f64::EPSILON
                        && (s.height - doc_h).abs() < f64::EPSILON
                });
                self.apply_layer_command(&doc_id, version, full, Command::SelectAll, cx)
            }
            "clear_selection" | "clear-selection" => {
                if let Err(value) = self.check_version(expected, version) {
                    return value;
                }
                self.apply_layer_command(
                    &doc_id,
                    version,
                    selection.is_none(),
                    Command::ClearSelection,
                    cx,
                )
            }
            "set_selection" | "set-selection" => {
                if let Err(value) = self.check_version(expected, version) {
                    return value;
                }
                let num = |key: &str| -> Option<f64> {
                    params
                        .get(key)
                        .and_then(Value::as_f64)
                        .filter(|v| v.is_finite())
                };
                let (Some(x), Some(y), Some(width), Some(height), Some(angle)) = (
                    num("x"),
                    num("y"),
                    num("width"),
                    num("height"),
                    num("angle"),
                ) else {
                    return error(
                        "invalid_input",
                        "x, y, width, height, and angle must be finite numbers",
                    );
                };
                if width <= 0.0 || height <= 0.0 {
                    return error("invalid_input", "width and height must be positive");
                }
                let Some(angle) = live_angle_degrees(angle) else {
                    return error(
                        "invalid_input",
                        "angle must convert to a finite degree value",
                    );
                };
                let next = SelectionState {
                    x,
                    y,
                    width,
                    height,
                    angle,
                    shape: None,
                    inverted: None,
                };
                let unchanged = selection.as_ref() == Some(&next);
                self.apply_layer_command(
                    &doc_id,
                    version,
                    unchanged,
                    Command::SetSelection { selection: next },
                    cx,
                )
            }
            "invert_selection" | "invert-selection" => {
                if let Err(value) = self.check_version(expected, version) {
                    return value;
                }
                self.apply_layer_command(&doc_id, version, false, Command::InvertSelection, cx)
            }
            "undo" | "redo" => {
                if let Some(refusal) =
                    Self::history_text_edit_error(self.state.read(cx).text_edit.is_some())
                {
                    return refusal;
                }
                if let Err(value) = self.check_version(expected, version) {
                    return value;
                }
                let undo = method == "undo";
                let core_cursor = self.sessions.get(&doc_id).and_then(|session| {
                    session
                        .loaded_document()
                        .registry
                        .history_query(&doc_id)
                        .map(|query| (query.cursor, query.entries.len()))
                });
                if !Self::core_history_can_step(core_cursor, undo) {
                    // The cursor cannot move, so do not call step_history: it
                    // would bump the version without moving the cursor and drop
                    // a pending canvas refresh, leaving a stale display.
                    return json!({"ok": true, "result": {"changed": false}});
                }
                match self.step_history(undo, cx) {
                    Ok(moved) => json!({"ok": true, "result": {"changed": moved}}),
                    Err(message) => error("internal_error", message.as_str()),
                }
            }
            _ => error("invalid_input", "Unknown bridge method"),
        }
    }
}

impl Drop for PhotrezApp {
    fn drop(&mut self) {
        if let Some(bridge) = self.bridge.as_mut() {
            bridge.cancel.store(true, Ordering::Relaxed);
            // Remove the handshake file this session published so a later
            // launch can reuse the path.
            drop(bridge.handshake.take());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Bridge, BridgeConsent, HandshakeFile, MAX_REQUEST_BYTES, PhotrezApp, bridge_token,
        challenge_proof, consent_expired, consent_redraw_deadline, control_enabled,
        crop_canvas_is_unchanged, crop_size_within_limit, delete_cropped_pixels_param,
        document_binding_mismatch, error, integral_pixel_dimensions, is_selection_only_command,
        live_angle_degrees, live_crop_options, normalized_adjustment, ordered_state_binding,
        preview_within_budget, projected_reorder_order, rasterize_decoded_total, read_request_line,
        rename_is_unchanged, rename_metadata_fits, state_layers_in_radians,
        state_selection_in_radians, visibility_is_unchanged, wants_render_bytes,
        write_binding_error, write_handshake,
    };
    use photrez_core::document::content::SelectionState;
    use photrez_core::protocol::Command;
    use serde_json::{Value, json};
    use std::io::Write;
    use std::net::{TcpListener, TcpStream};
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::thread;
    use std::time::{Duration, Instant};

    static NEXT_TEMP_DIR: AtomicU64 = AtomicU64::new(1);

    /// Owns one fixture directory. `Drop` removes it on success and while a
    /// failed assertion unwinds, so one test never leaves a file for the next.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(label: &str) -> Self {
            let base = std::env::temp_dir();
            let base = std::fs::canonicalize(&base).unwrap_or(base);
            loop {
                let id = NEXT_TEMP_DIR.fetch_add(1, Ordering::Relaxed);
                let path = base.join(format!("photrez-{label}-{}-{id}", std::process::id()));
                match std::fs::create_dir(&path) {
                    Ok(()) => return Self(path),
                    Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                    Err(error) => panic!("create fixture directory: {error}"),
                }
            }
        }

        fn path(&self) -> &std::path::Path {
            self.0.as_path()
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn request_line_rejects_oversize_payload() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let address = listener.local_addr().expect("address");
        let writer = thread::spawn(move || {
            let Ok(mut client) = TcpStream::connect(address) else {
                return;
            };
            let payload = vec![b'a'; MAX_REQUEST_BYTES + 1];
            let _ = client.write_all(&payload);
        });
        let (stream, _) = listener.accept().expect("accept");
        let cancel = AtomicBool::new(false);
        assert!(read_request_line(&stream, &cancel).is_none());
        drop(stream);
        let _ = writer.join();
    }

    #[test]
    fn handshake_file_rejects_existing_file() {
        // Red: the fixture used a shared temp path and removed it only after
        // both assertions, so a failed assert left the file for the next run.
        let temp = TempDir::new("handshake");
        let path = temp.path().join("handshake.json");
        std::fs::write(&path, b"existing").expect("seed");
        let payload = json!({"session_id": "s", "token": "t", "port": 1});
        assert!(write_handshake(&path, &payload).is_err());
        assert_eq!(std::fs::read(&path).expect("read"), b"existing");
    }

    #[test]
    fn handshake_cleanup_spares_a_temp_name_it_did_not_create() {
        // Red: an occupant at the predictable temp name was deleted when the
        // exclusive create failed. Green: cleanup is armed after the create.
        let temp = TempDir::new("handshake-temp-occupant");
        let path = temp.path().join("handshake.json");
        let file_name = path
            .file_name()
            .expect("handshake file name")
            .to_string_lossy();
        // Cover every counter value this process can reach in the suite, so the
        // test does not depend on test order or the shared counter.
        let occupants: Vec<_> = (0..1024)
            .map(|n| {
                temp.path()
                    .join(format!(".{file_name}.{}.{n}.tmp", std::process::id()))
            })
            .collect();
        for occupant in &occupants {
            std::fs::write(occupant, b"occupant").expect("seed temp occupant");
        }
        let payload = json!({"session_id": "s", "token": "t", "port": 1});
        assert!(write_handshake(&path, &payload).is_err());
        assert!(
            occupants.iter().all(|occupant| occupant.exists()),
            "cleanup must not delete a temp file this call did not create"
        );
    }

    #[cfg(windows)]
    #[test]
    fn handshake_file_grants_access_only_to_the_current_user() {
        // Red: the file inherited the parent directory DACL, so another local
        // user could read the session token. Green: the DACL is replaced with
        // one allow ACE for the current user before token bytes are written.
        let temp = TempDir::new("handshake-acl");
        let path = temp.path().join("handshake.json");
        let payload = json!({"session_id": "s", "token": "token-abc", "port": 1});
        write_handshake(&path, &payload).expect("write handshake");
        assert!(
            super::handshake_acl::only_current_user_has_access(&path),
            "the token file must not be readable by other users"
        );
    }

    #[test]
    fn stopped_bridge_removes_its_own_handshake_file() {
        // Red: `start` never tracked the handshake it wrote, so the file
        // survived the session and a later launch at the same path failed with
        // AlreadyExists and disabled live control without a diagnostic.
        // Green: the file is removed when the bridge stops, and a file another
        // session wrote is left alone.
        let temp = TempDir::new("handshake-drop");
        let path = temp.path().join("handshake.json");
        let payload = json!({"session_id": "session-a", "token": "token", "port": 1});
        let written = write_handshake(&path, &payload).expect("handshake is written");

        let handshake = HandshakeFile {
            path: path.clone(),
            written: written.clone(),
        };
        assert!(path.exists(), "the session published the handshake");
        drop(handshake);
        assert!(!path.exists(), "a stopped session removes its handshake");

        write_handshake(
            &path,
            &json!({"session_id": "session-b", "token": "t2", "port": 2}),
        )
        .expect("a later launch reuses the path");
        let stale = HandshakeFile {
            path: path.clone(),
            written,
        };
        drop(stale);
        assert!(
            path.exists(),
            "a stale guard must not delete another session's handshake"
        );
    }

    #[test]
    fn matching_visibility_request_is_a_no_op() {
        // Red: the handler dispatched SetLayersVisible for every request,
        // even when the layer already had the requested state, so the version
        // advanced and history was marked dirty. Green: the unchanged decision
        // short-circuits through apply_layer_command with changed:false.
        let visible = json!({"layer_id": "l1", "visible": true});
        assert!(visibility_is_unchanged(&visible, true));
        assert!(!visibility_is_unchanged(&visible, false));
        let hidden = json!({"layer_id": "l2", "visible": false});
        assert!(visibility_is_unchanged(&hidden, false));
        assert!(!visibility_is_unchanged(&hidden, true));
        // Missing state must dispatch instead of counting as a match.
        assert!(!visibility_is_unchanged(&json!({"layer_id": "l3"}), true));
    }

    #[test]
    fn handshake_fixture_file_is_removed_on_assertion_failure() {
        // Red: the fixture wrote to the directory itself, so `seed` panicked
        // and catch_unwind saw a setup error instead of the assertion under
        // test. Green: a file inside the owned directory carries the bytes,
        // the panic names the deliberate assertion, and Drop removes the tree.
        let mut leaked = None;
        let failed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let temp = TempDir::new("handshake-panic");
            leaked = Some(temp.path().to_path_buf());
            let path = temp.path().join("handshake.json");
            std::fs::write(&path, b"fixture").expect("seed");
            assert_eq!(std::fs::read(&path).expect("read"), b"different");
        }));
        let payload = failed.expect_err("the inner assertion must fail");
        let message = payload
            .downcast_ref::<String>()
            .map(String::as_str)
            .or_else(|| payload.downcast_ref::<&'static str>().copied())
            .expect("panic payload must carry a message");
        assert!(
            message.contains("assertion"),
            "panic must come from the deliberate assertion, not setup: {message}"
        );
        let path = leaked.expect("fixture path");
        assert!(!path.exists(), "the fixture directory must be gone");
        assert!(
            !path.join("handshake.json").exists(),
            "the fixture file must be gone"
        );
    }

    #[test]
    fn ui_snapshot_history_availability_uses_the_core_cursor_only() {
        // Red: the snapshot used can_undo_document/can_redo_document, which also
        // count a live transform drag and the crop tool's mini history. Those
        // sources cannot be moved by a bridge undo, so the snapshot advertised
        // a command that did nothing. Green: only the core cursor is read.
        let availability = PhotrezApp::core_history_availability;
        assert_eq!(availability(None), (false, false));
        assert_eq!(availability(Some((0, 0))), (false, false));
        assert_eq!(availability(Some((0, 2))), (false, true));
        assert_eq!(availability(Some((2, 2))), (true, false));
        assert_eq!(availability(Some((1, 3))), (true, true));
    }

    /// RED: undo/redo at a cursor boundary still called step_history, which
    /// bumped the core version without moving the cursor and discarded the
    /// pending canvas refresh, leaving the display stale. GREEN: the boundary
    /// is checked first and reports changed:false without stepping.
    #[test]
    fn bridge_undo_redo_skips_a_no_op_cursor_step() {
        let can_step = PhotrezApp::core_history_can_step;
        assert!(!can_step(None, true), "no document: undo cannot move");
        assert!(!can_step(None, false), "no document: redo cannot move");
        assert!(
            !can_step(Some((0, 3)), true),
            "oldest entry: undo is a no-op"
        );
        assert!(can_step(Some((1, 3)), true), "undo can move back one entry");
        assert!(
            !can_step(Some((3, 3)), false),
            "newest entry: redo is a no-op"
        );
        assert!(
            can_step(Some((2, 3)), false),
            "redo can move forward one entry"
        );
        let dispatch = include_str!("agent_bridge.rs")
            .split("fn execute_bridge_request(")
            .nth(1)
            .expect("request dispatcher")
            .split("\"undo\" | \"redo\"")
            .nth(1)
            .expect("undo/redo arm")
            .split("\n            _ =>")
            .next()
            .expect("undo/redo arm only");
        let guard = dispatch
            .find("core_history_can_step")
            .expect("undo/redo boundary guard");
        let step = dispatch
            .find("self.step_history")
            .expect("undo/redo history step");
        assert!(
            guard < step,
            "the boundary check must run before step_history"
        );
    }

    #[test]
    fn state_without_document_returns_actionable_error() {
        // RED before fix: missing documents reused the unknown-session error.
        // GREEN: callers get a distinct code and know to open a document.
        let response = super::error("no_document", "No document is open");
        assert_eq!(response["error"]["code"], "no_document");
        assert_eq!(
            response["error"]["next_action"],
            "Open a document and retry."
        );

        let active_core = include_str!("agent_bridge.rs")
            .split("fn active_core(")
            .nth(1)
            .expect("active_core body")
            .split("\n    fn ")
            .next()
            .expect("active_core only");
        assert!(active_core.contains("error(\"no_document\", \"No document is open\")"));
        assert!(
            active_core.contains("error(\"session_unknown\", \"The active session is missing\")")
        );
    }

    /// RED before fix: undo and redo stepped core history while an inline text
    /// edit was open, moving history under an edit the caller had not finished.
    /// GREEN: the guard refuses both commands before any history step.
    #[test]
    fn bridge_undo_redo_refuses_an_open_text_edit() {
        let refusal =
            PhotrezApp::history_text_edit_error(true).expect("an open edit refuses the command");
        assert_eq!(refusal["error"]["code"], "text_edit_open");
        assert!(
            PhotrezApp::history_text_edit_error(false).is_none(),
            "a closed editor does not block undo"
        );
    }

    /// RED: a same-name rename of the Background layer was reported as a no-op,
    /// so the Background flag and its locks stayed set. GREEN: only an ordinary
    /// layer with the same name is skipped.
    #[test]
    fn same_name_rename_of_the_background_layer_is_not_a_noop() {
        let layer = json!({"name": "Background"});
        assert!(
            !rename_is_unchanged(&layer, "Background", true),
            "core clears Background state even when the name matches"
        );
        assert!(rename_is_unchanged(&layer, "Background", false));
        assert!(!rename_is_unchanged(&layer, "Other", false));
    }

    /// RED: the snapshot advertised rasterize_layer for the layer a text edit
    /// held open, while the request path refused that layer. GREEN: the
    /// advertised enablement applies the same target-layer check.
    #[test]
    fn ui_snapshot_hides_rasterize_for_the_open_text_layer() {
        let source = include_str!("agent_bridge.rs");
        let enablement = source
            .split("let rasterize = if !visibility.0 {")
            .nth(1)
            .expect("rasterize enablement")
            .split("let (enablement")
            .next()
            .expect("rasterize enablement only");
        assert!(
            enablement.contains("text_edit_layer") && enablement.contains("active_layer_id"),
            "the enablement must refuse the layer the edit has open"
        );
        assert!(
            enablement.contains("active_layer_type")
                && enablement.contains("LayerType::Shape")
                && enablement.contains("LayerType::Text"),
            "the enablement must match the shape-or-text dispatch check"
        );
        let table = source
            .split("let (enablement, available, unavailable) = command_enablement(&[")
            .nth(1)
            .expect("enablement table")
            .split("]);")
            .next()
            .expect("enablement list");
        assert!(table.contains("(\"rasterize_layer\", rasterize.0, rasterize.1)"));
    }

    /// RED: the listener waited on the editor reply with no deadline, so one
    /// stalled frame pinned the single connection slot. GREEN: the wait is
    /// bounded and a timeout is reported to the caller.
    #[test]
    fn bridge_reply_wait_is_bounded() {
        let source = include_str!("agent_bridge.rs");
        let wait = source
            .split("let response = match reply_rx")
            .nth(1)
            .expect("reply wait")
            .split("let mut text")
            .next()
            .expect("reply wait only");
        assert!(wait.contains("recv_timeout(REPLY_TIMEOUT)"));
        assert!(
            !wait.contains("recv()"),
            "an unbounded reply wait must not come back"
        );
        assert!(wait.contains("request_timeout"));
        assert!(source.contains("\"request_timeout\" =>"));
        // A write that timed out may still be applied by the editor. The
        // guidance must not tell the caller to retry blindly.
        let timed_out = error("request_timeout", "late reply");
        let guidance = timed_out["error"]["next_action"]
            .as_str()
            .expect("timeout guidance");
        assert!(guidance.contains("unknown"));
    }

    #[test]
    fn rasterize_layer_refuses_the_open_text_layer_and_keeps_its_version() {
        // RED before fix: rasterization read an open text layer and applied it.
        // GREEN: it refuses that layer and applies against the captured version.
        let source = include_str!("agent_bridge.rs");
        let rasterize = source
            .split("\"rasterize_layer\" | \"rasterize-layer\" => {")
            .nth(1)
            .expect("rasterize layer arm")
            .split("\n            \"resize_canvas\"")
            .next()
            .expect("rasterize layer arm only");
        let edit_guard = rasterize
            .find("text_edit_layer_matches")
            .expect("open edit layer guard");
        let version_check = rasterize
            .find("self.check_version(expected, version)")
            .expect("captured version check");
        let render = rasterize.find("let rendered =").expect("layer render");
        let apply = rasterize
            .find("self.apply_layer_command(")
            .expect("layer command");
        assert!(
            edit_guard < render,
            "the editor guard must run before rendering"
        );
        assert!(
            version_check < render && render < apply,
            "the command must use the checked version after rendering"
        );

        let apply_layer_command = source
            .split("fn apply_layer_command(")
            .nth(1)
            .expect("layer command implementation")
            .split("pub(crate) fn handle_bridge_request")
            .next()
            .expect("layer command body only");
        assert!(
            apply_layer_command.contains("expected_version: Some(version)"),
            "the command must reject a newer document state"
        );
        assert!(PhotrezApp::text_edit_layer_matches(
            Some("editing"),
            "editing"
        ));
        assert!(!PhotrezApp::text_edit_layer_matches(
            Some("editing"),
            "other"
        ));
        assert!(!PhotrezApp::text_edit_layer_matches(None, "editing"));
    }

    #[test]
    fn live_opacity_write_cancels_the_pending_slider_drag() {
        // RED: a live set_layer_opacity committed while an opacity drag was
        // open, and releasing the slider committed the drag's stale value.
        // GREEN: a changed live write for a covered layer cancels the drag's
        // queued value and preview before the command applies.
        let source = include_str!("agent_bridge.rs");
        let branch = source
            .split("\"set_layer_opacity\" | \"set-layer-opacity\" =>")
            .nth(1)
            .expect("opacity branch")
            .split("\"rename_layer\" | \"rename-layer\" =>")
            .next()
            .expect("opacity branch end");
        let guard = branch
            .find("if !unchanged {")
            .expect("only a changed write cancels the drag");
        let cancel = branch
            .find("self.cancel_opacity_drag_for(layer_id, cx)")
            .expect("drag cancellation");
        let preview = branch
            .find("self.invalidate_slider_preview_for(layer_id, cx)")
            .expect("stale preview invalidation");
        let apply = branch
            .find("self.apply_layer_command(")
            .expect("layer command");
        assert!(guard < cancel && cancel < apply);
        assert!(
            guard < preview && preview < apply,
            "the stale preview is invalidated before the command applies"
        );
    }

    #[test]
    fn ui_snapshot_disables_history_while_text_edit_is_open() {
        // RED before fix: the snapshot enabled history from the cursor alone.
        // GREEN: an open editor disables both actions without bypassing the cursor.
        let snapshot = include_str!("agent_bridge.rs")
            .split("fn ui_snapshot(")
            .nth(1)
            .expect("ui snapshot")
            .split("fn apply_layer_command(")
            .next()
            .expect("ui snapshot body only");
        assert!(
            snapshot.contains("ui_history_availability"),
            "snapshot history must account for text editing"
        );
        assert!(
            snapshot.contains("let text_edit_open = self.state.read(cx).text_edit.is_some()"),
            "snapshot must use the open editor state"
        );
        assert!(snapshot.contains("else if text_edit_open"));
        assert_eq!(
            PhotrezApp::ui_history_availability(true, true, Some((1, 3))),
            (false, false)
        );
        assert_eq!(
            PhotrezApp::ui_history_availability(true, false, Some((1, 3))),
            (true, true)
        );
        assert_eq!(
            PhotrezApp::ui_history_availability(false, false, Some((1, 3))),
            (false, false)
        );
        assert_eq!(
            PhotrezApp::ui_history_availability(true, false, Some((0, 3))),
            (false, true)
        );
        assert_eq!(
            PhotrezApp::ui_history_availability(true, false, Some((3, 3))),
            (true, false)
        );
    }

    /// RED before fix: no proof existed, so any loopback listener could answer.
    /// GREEN: the digest depends on both the secret token and the fresh nonce.
    #[test]
    fn challenge_proof_binds_the_token_and_nonce() {
        let proof = challenge_proof("token-abc", "n1");
        assert_eq!(proof, challenge_proof("token-abc", "n1"));
        assert_ne!(proof, challenge_proof("token-xyz", "n1"));
        assert_ne!(proof, challenge_proof("token-abc", "n2"));
    }

    #[test]
    fn bridge_token_is_unpredictable_and_carries_no_process_identity() {
        let first = bridge_token().expect("random source must work in tests");
        let second = bridge_token().expect("random source must work in tests");

        assert_ne!(first, second);
        assert_eq!(first.len(), 70);
        assert!(first.starts_with("token-"));
        assert!(first[6..].bytes().all(|byte| byte.is_ascii_hexdigit()));
        assert!(!first[6..].contains('-'));

        // The old format embedded the pid and port after a second separator.
        let predictable = format!("token-{}-{}", std::process::id(), 65535);
        assert!(!first.contains(&predictable));
        assert!(!second.contains(&predictable));
    }

    #[test]
    fn only_state_generates_render_bytes() {
        // Red: every request composited the canvas before dispatch.
        assert!(wants_render_bytes("state"));
        assert!(!wants_render_bytes("rename_layer"));
        assert!(!wants_render_bytes("set_zoom"));
    }

    #[test]
    fn live_rasterize_budget_is_inclusive_at_the_limit() {
        // Red: the live rasterize arm dispatched a new bitmap without the
        // decoded-budget preflight the headless path runs.
        const LIMIT: u64 = crate::services::ptz_limits::MAX_DOCUMENT_DECODED_RGBA_BYTES;
        // 16384 x 16384 RGBA is exactly the per-document limit.
        assert_eq!(rasterize_decoded_total(0, 16_384, 16_384), Ok(LIMIT));
        assert_eq!(
            rasterize_decoded_total(LIMIT - 4, 1, 1),
            Ok(LIMIT),
            "a total exactly on the limit stays valid"
        );
        let over = rasterize_decoded_total(LIMIT, 1, 1).expect_err("one byte over is refused");
        assert!(over.contains("per-document limit"), "{over}");
        let overflow = rasterize_decoded_total(0, u32::MAX, u32::MAX)
            .expect_err("an overflowing bitmap is refused");
        assert!(overflow.contains("overflow"), "{overflow}");
        let zero = rasterize_decoded_total(0, 0, 1).expect_err("zero width is refused");
        assert!(zero.contains("dimensions"), "{zero}");
    }

    #[test]
    fn crop_size_limit_matches_the_headless_path() {
        // Red: live crop_canvas accepted sizes the loader rejects on open.
        let limit = crate::services::ptz_limits::MAX_LAYER_DIMENSION as f64;
        assert!(crop_size_within_limit(limit, limit));
        assert!(!crop_size_within_limit(limit + 1.0, 1.0));
        assert!(!crop_size_within_limit(1.0, limit + 1.0));
    }

    #[test]
    fn crop_pixel_deletion_honors_the_caller_and_defaults_to_true() {
        // Red: live apply_crop always sent true and discarded pixels silently.
        assert_eq!(delete_cropped_pixels_param(&json!({})), Ok(true));
        assert_eq!(
            delete_cropped_pixels_param(&json!({"delete_cropped_pixels": false})),
            Ok(false)
        );
        let rejected = delete_cropped_pixels_param(&json!({"delete_cropped_pixels": "false"}))
            .expect_err("a non-boolean flag must fail");
        assert_eq!(rejected["error"]["code"], "invalid_input");
    }

    #[test]
    fn live_crop_forwards_explicit_options_and_rejects_bad_ones() {
        // Red: live apply_crop dropped rotation, target size, and fill, so a
        // versioned request applied a different crop than the caller asked for.
        let options = live_crop_options(&json!({
            "rotation": std::f64::consts::FRAC_PI_2,
            "target_width": 20.0,
            "target_height": 10.0,
            "fill_background": "#11223344",
        }))
        .expect("explicit options are accepted");
        assert!((options.rotation.expect("rotation") - 90.0).abs() < 1e-9);
        assert_eq!(options.target_width, Some(20.0));
        assert_eq!(options.target_height, Some(10.0));
        assert_eq!(options.fill_background, Some([0x11, 0x22, 0x33, 0x44]));

        let defaulted = live_crop_options(&json!({})).expect("absent options use defaults");
        assert!(defaulted.rotation.is_none());
        assert!(defaulted.target_width.is_none());
        assert!(defaulted.fill_background.is_none());

        for (payload, expected) in [
            (
                json!({"rotation": "90"}),
                "rotation must be a finite number",
            ),
            (
                json!({"target_width": 10.5, "target_height": 10.0}),
                "whole pixels",
            ),
            (json!({"target_width": 10.0}), "supplied together"),
            (json!({"fill_background": "red"}), "fill_background"),
            (json!({"fill_background": 7}), "must be a string"),
        ] {
            let rejected =
                live_crop_options(&payload).expect_err("a bad live crop option must fail");
            assert_eq!(rejected["error"]["code"], "invalid_input");
            let message = rejected["error"]["message"]
                .as_str()
                .expect("error message");
            assert!(message.contains(expected), "unexpected message: {message}");
        }
    }

    #[test]
    fn write_binding_rejects_a_different_state_document() {
        // Red: a tab switch with a matching version redirected the write.
        assert!(!document_binding_mismatch(None, "doc-a"));
        assert!(!document_binding_mismatch(Some("doc-a"), "doc-a"));
        assert!(document_binding_mismatch(Some("doc-a"), "doc-b"));
    }

    #[test]
    fn write_binding_requires_the_prepared_document_id() {
        // Red: a write prepared from B's state passed while A was active
        // whenever B's version matched A's. The request carried no proof of
        // which document it was prepared from.
        let other = write_binding_error(
            Some("doc-a"),
            &json!({"document_id": "doc-b", "session_generation": 1, "expected_version": 1}),
            "doc-a",
            1,
            1,
        )
        .expect("a write prepared for another document must fail");
        assert_eq!(other["error"]["code"], "document_conflict");

        let missing = write_binding_error(Some("doc-a"), &json!({}), "doc-a", 1, 1)
            .expect("a write without a prepared id must fail");
        assert_eq!(missing["error"]["code"], "invalid_input");

        // Green: after reading B's state, a write prepared from B succeeds on B.
        assert_eq!(
            write_binding_error(
                Some("doc-b"),
                &json!({"document_id": "doc-b", "session_generation": 1, "expected_version": 1}),
                "doc-b",
                1,
                1,
            ),
            None
        );

        // A tab switch after reading A is still refused, even with B's id.
        let switched = write_binding_error(
            Some("doc-a"),
            &json!({"document_id": "doc-b", "session_generation": 1, "expected_version": 1}),
            "doc-b",
            1,
            1,
        )
        .expect("a tab switch must fail");
        assert_eq!(switched["error"]["code"], "document_conflict");
    }

    #[test]
    fn state_preview_skips_canvases_above_the_json_budget() {
        // Red: state mapped every composite byte to a JSON value, so a large
        // canvas built an oversized array on the UI thread before the client
        // could truncate the frame.
        // Green: canvases above the pixel budget omit the preview; small ones
        // keep the existing bytes.
        assert!(preview_within_budget(1.0, 1.0));
        assert!(preview_within_budget(1000.0, 1000.0));
        assert!(!preview_within_budget(1024.0, 1024.0));
        assert!(!preview_within_budget(4096.0, 4096.0));
        assert!(!preview_within_budget(2_000_000.0, 1.0));
    }

    #[test]
    fn write_binding_requires_a_successful_state_read() {
        // Red: a write with a matching document id and generation passed while
        // state_doc_id was still None, so it bound to no successful read.
        // Green: the missing binding is refused before any request field is read.
        let params =
            json!({"document_id": "doc-a", "session_generation": 1, "expected_version": 5});
        let unbound = write_binding_error(None, &params, "doc-a", 1, 5)
            .expect("a write without a state read must fail");
        assert_eq!(unbound["error"]["code"], "document_conflict");
        assert_eq!(
            write_binding_error(Some("doc-a"), &params, "doc-a", 1, 5),
            None
        );
    }

    #[test]
    fn write_binding_rejects_a_version_newer_than_the_state_read() {
        // Red: an edit reply advanced the version while the write still used
        // older layer data, and the binding accepted the newer version.
        // Green: the write must reuse the version from the state read that
        // supplied its data.
        let params =
            json!({"document_id": "doc-a", "session_generation": 1, "expected_version": 6});
        let stale = write_binding_error(Some("doc-a"), &params, "doc-a", 1, 5)
            .expect("a version newer than the state read must fail");
        assert_eq!(stale["error"]["code"], "version_conflict");
        assert_eq!(
            write_binding_error(Some("doc-a"), &params, "doc-a", 1, 6),
            None
        );
        let missing = write_binding_error(
            Some("doc-a"),
            &json!({"document_id": "doc-a", "session_generation": 1}),
            "doc-a",
            1,
            6,
        )
        .expect("a write without a version must fail");
        assert_eq!(missing["error"]["code"], "invalid_input");
    }

    #[test]
    fn consent_expiry_is_distinct_from_no_grant() {
        // Red: an expired grant was reported as no grant, so the shell could
        // not offer renewal. Green: expiry is an observable separate state.
        let bridge = |consent, expires| Bridge {
            session_id: "session".to_owned(),
            token: "token".to_owned(),
            consent,
            consent_expires: expires,
            consent_generation: 1,
            consent_redraw: None,
            cancel: Arc::new(AtomicBool::new(false)),
            handshake: None,
            state_doc_id: None,
            state_generation: 0,
            state_version: 0,
            document_instance_generation: 0,
        };
        assert!(!consent_expired(&bridge(BridgeConsent::None, None)));
        assert!(consent_expired(&bridge(BridgeConsent::Read, None)));
        assert!(!consent_expired(&bridge(
            BridgeConsent::Read,
            Some(Instant::now() + Duration::from_secs(60))
        )));
        assert!(consent_expired(&bridge(
            BridgeConsent::ReadWrite,
            Some(Instant::now() - Duration::from_secs(1))
        )));
    }

    #[test]
    fn consent_redraw_targets_only_the_current_unexpired_grant() {
        // Red: the shell repainted only on another render, so an idle window
        // kept showing the granted controls after the deadline; a redraw from
        // a revoked grant could also flip a fresh one. Green: only the current
        // live grant yields a deadline and generation for the one-shot timer.
        let future = Instant::now() + Duration::from_secs(60);
        let past = Instant::now() - Duration::from_secs(1);
        let bridge = |consent, expires| Bridge {
            session_id: "session".to_owned(),
            token: "token".to_owned(),
            consent,
            consent_expires: expires,
            consent_generation: 7,
            consent_redraw: None,
            cancel: Arc::new(AtomicBool::new(false)),
            handshake: None,
            state_doc_id: None,
            state_generation: 0,
            state_version: 0,
            document_instance_generation: 0,
        };
        assert_eq!(consent_redraw_deadline(None), None);
        assert_eq!(
            consent_redraw_deadline(Some(&bridge(BridgeConsent::None, Some(future)))),
            None
        );
        assert_eq!(
            consent_redraw_deadline(Some(&bridge(BridgeConsent::Read, Some(past)))),
            None
        );
        assert_eq!(
            consent_redraw_deadline(Some(&bridge(BridgeConsent::ReadWrite, Some(future)))),
            Some((7, future))
        );
    }

    #[test]
    fn write_binding_rejects_a_stale_session_generation() {
        // Red: a write prepared from the state read before a session reload
        // passed the document id and version checks and hit the new session.
        // Green: the request must carry the generation of the latest read.
        let params =
            json!({"document_id": "doc-a", "session_generation": 2, "expected_version": 2});
        let stale = write_binding_error(Some("doc-a"), &params, "doc-a", 3, 2)
            .expect("a write from an earlier session must fail");
        assert_eq!(stale["error"]["code"], "document_conflict");

        let missing = write_binding_error(
            Some("doc-a"),
            &json!({"document_id": "doc-a"}),
            "doc-a",
            3,
            2,
        )
        .expect("a write without a generation must fail");
        assert_eq!(missing["error"]["code"], "invalid_input");

        assert_eq!(
            write_binding_error(Some("doc-a"), &params, "doc-a", 2, 2),
            None
        );
    }

    #[test]
    fn fit_to_screen_persists_the_core_derived_camera() {
        // Red: the arm recomputed the camera from the app's stale display size
        // after a resize, so the core dimensions never reached the viewport.
        // Green: the already-computed target is persisted directly.
        let source = include_str!("agent_bridge.rs");
        let arm = source
            .split("\"fit_to_screen\" | \"fit-to-screen\" => {")
            .nth(1)
            .expect("fit arm")
            .split("json!({\"ok\": true")
            .next()
            .expect("arm body");
        assert!(arm.contains("self.set_camera(target, cx);"));
        assert!(!arm.contains("self.fit_to_screen(cx);"));
    }

    #[test]
    fn full_frame_crop_noop_requires_no_selection() {
        // Red: the fast path skipped every full-frame crop, so a live crop
        // over a selection never reached core and left the selection in place.
        // Green: an active selection forces dispatch even for a full frame.
        assert!(crop_canvas_is_unchanged(
            0.0, 0.0, 10.0, 20.0, 10.0, 20.0, false
        ));
        assert!(!crop_canvas_is_unchanged(
            0.0, 0.0, 10.0, 20.0, 10.0, 20.0, true
        ));
        // A fractional origin still dispatches, with or without a selection.
        assert!(!crop_canvas_is_unchanged(
            1.5, 0.0, 10.0, 20.0, 10.0, 20.0, false
        ));
        assert!(!crop_canvas_is_unchanged(
            1.5, 0.0, 10.0, 20.0, 10.0, 20.0, true
        ));
    }

    #[test]
    fn accessibility_enabled_state_is_unknown_without_a_disabled_source() {
        // Red: a missing aria.disabled defaulted to enabled, so a control the
        // tree could not describe was advertised as available.
        // Green: only a boolean source decides; anything else is null.
        assert_eq!(
            control_enabled(&json!({"aria": {"disabled": true}})),
            json!(false)
        );
        assert_eq!(
            control_enabled(&json!({"aria": {"disabled": false}})),
            json!(true)
        );
        assert_eq!(control_enabled(&json!({"aria": {}})), json!(null));
        assert_eq!(control_enabled(&json!({})), json!(null));
        // A non-boolean disabled value is not evidence of enabled either.
        assert_eq!(
            control_enabled(&json!({"aria": {"disabled": "false"}})),
            json!(null)
        );
    }

    #[test]
    fn live_dimensions_must_be_whole_pixels() {
        // Red: resize_canvas, crop_canvas and apply_crop accepted fractional
        // sizes, so core truncated them and the reported size did not match.
        // Green: all three guards run before dispatch; origins stay free.
        assert!(integral_pixel_dimensions(10.0, 20.0));
        assert!(!integral_pixel_dimensions(10.5, 20.0));
        assert!(!integral_pixel_dimensions(10.0, 20.25));
        let source = include_str!("agent_bridge.rs");
        let production = source
            .split("mod tests {")
            .next()
            .expect("production source");
        assert_eq!(
            production
                .matches("if !integral_pixel_dimensions(width, height)")
                .count(),
            3
        );
    }

    #[test]
    fn live_angles_are_converted_from_radians_to_degrees() {
        // Red: live transform_layer and set_selection passed documented radian
        // inputs to core, which stores degrees, so a 90-degree intent became a
        // 1.57-degree edit and the no-op compare never matched. A finite radian
        // input could also overflow to infinite degrees and reach core.
        // Green: the bridge converts at the boundary, rejects a non-finite
        // conversion as invalid input, and uses the value before either compare.
        assert!((live_angle_degrees(std::f64::consts::PI).unwrap() - 180.0).abs() < 1e-9);
        assert!((live_angle_degrees(std::f64::consts::FRAC_PI_2).unwrap() - 90.0).abs() < 1e-9);
        assert!(live_angle_degrees(0.0).unwrap().abs() < 1e-9);
        assert!(live_angle_degrees(1e308).is_none());
        let source = include_str!("agent_bridge.rs");
        let transform = source
            .split("\"transform_layer\" | \"transform-layer\" => {")
            .nth(1)
            .expect("transform arm")
            .split("\"viewport_state\" | \"viewport-state\" => {")
            .next()
            .expect("arm body");
        let converted = transform
            .find("let Some(rotation) = live_angle_degrees(rotation) else")
            .expect("converted rotation");
        let compared = transform
            .find("same(\"rotation\", rotation)")
            .expect("rotation no-op compare");
        assert!(converted < compared);
        let selection = source
            .split("\"set_selection\" | \"set-selection\" => {")
            .nth(1)
            .expect("set_selection arm")
            .split("\"invert_selection\" | \"invert-selection\" => {")
            .next()
            .expect("arm body");
        let converted = selection
            .find("let Some(angle) = live_angle_degrees(angle) else")
            .expect("converted angle");
        let compared = selection
            .find("let unchanged")
            .expect("selection no-op compare");
        assert!(converted < compared);
    }

    #[test]
    fn state_angles_are_returned_in_radians() {
        // Red: state returned core's stored degrees, but requests take
        // radians, so copying state.rotation (90) into a later request
        // rotated by 90 radians instead. Green: only the serialized state
        // copy converts back to radians.
        let layers = vec![json!({"layer_id": "ink", "transform": {"rotation": 90.0}})];
        let converted = state_layers_in_radians(&layers);
        let rotation = converted[0]["transform"]["rotation"]
            .as_f64()
            .expect("rotation");
        assert!(
            (rotation - std::f64::consts::FRAC_PI_2).abs() < 1e-12,
            "{rotation}"
        );
        assert_eq!(layers[0]["transform"]["rotation"], json!(90.0));
        let selection = Some(SelectionState {
            x: 0.0,
            y: 0.0,
            width: 10.0,
            height: 10.0,
            angle: 180.0,
            shape: None,
            inverted: None,
        });
        let angle = state_selection_in_radians(&selection)["angle"]
            .as_f64()
            .expect("angle");
        assert!((angle - std::f64::consts::PI).abs() < 1e-12, "{angle}");
        assert_eq!(state_selection_in_radians(&None), Value::Null);
    }

    #[test]
    fn live_adjustment_and_transform_writes_cancel_open_drags() {
        // Red: releasing a slider or Move drag after a live write committed
        // the drag's retained pre-write value over the live result. Green:
        // each changed live write cancels the covering drag before applying,
        // mirroring the opacity drag guard.
        let source = include_str!("agent_bridge.rs");
        for (arm, next) in [
            (
                "\"set_layer_adjustment\" | \"set-layer-adjustment\" =>",
                "\"clear_layer_adjustment\" | \"clear-layer-adjustment\" =>",
            ),
            (
                "\"clear_layer_adjustment\" | \"clear-layer-adjustment\" =>",
                "\"rasterize_layer\" | \"rasterize-layer\" =>",
            ),
        ] {
            let body = source
                .split(arm)
                .nth(1)
                .expect("adjustment arm")
                .split(next)
                .next()
                .expect("arm body");
            let guard = body
                .find("if !unchanged {")
                .expect("only a changed write cancels the drag");
            let cancel = body
                .find("self.cancel_adjustment_drag_for(layer_id, cx)")
                .expect("drag cancellation");
            let apply = body.find("self.apply_layer_command(").expect("apply");
            assert!(guard < cancel && cancel < apply, "{arm}");
        }
        let transform = source
            .split("\"transform_layer\" | \"transform-layer\" => {")
            .nth(1)
            .expect("transform arm")
            .split("\"viewport_state\" | \"viewport-state\" => {")
            .next()
            .expect("arm body");
        let guard = transform.find("if !unchanged {").expect("changed guard");
        let cancel = transform
            .find("self.cancel_transform_drag(cx)")
            .expect("drag cancellation");
        let apply = transform.find("self.apply_layer_command(").expect("apply");
        assert!(guard < cancel && cancel < apply);
        let crop = source
            .split("\"apply_crop\" | \"apply-crop\" => {")
            .nth(1)
            .expect("crop arm")
            .split("\"transform_layer\" | \"transform-layer\" => {")
            .next()
            .expect("crop body");
        let check = crop
            .find("reject_destructive_parametric_crossings(")
            .expect("crossing check");
        let apply = crop.find("self.apply_layer_command(").expect("apply");
        assert!(check < apply, "the crossing check runs before dispatch");
    }

    #[test]
    fn rename_metadata_budget_counts_the_projected_names() {
        // RED before fix: repeated live renames could push document.json
        // past the loader limit, after which no save could write the
        // edited document. GREEN: the projection refuses over-budget
        // renames and allows ordinary ones.
        use photrez_core::document::content::{PtzDocumentContent, PtzLayer};
        let layer = |id: &str, name: String| {
            serde_json::from_value::<PtzLayer>(json!({
                "id": id,
                "name": name,
                "type": "raster",
                "visible": true,
                "opacity": 1.0,
                "locked": false,
                "blendMode": "normal",
                "transform": {"x": 0.0, "y": 0.0, "scaleX": 1.0, "scaleY": 1.0, "rotation": 0.0, "flipH": false, "flipV": false},
                "width": 1.0,
                "height": 1.0,
            }))
            .expect("layer parses")
        };
        let mut content: PtzDocumentContent = serde_json::from_value(json!({
            "id": "doc", "name": "Doc", "width": 1.0, "height": 1.0,
            "layers": [], "selection": null,
        }))
        .expect("content parses");
        assert!(
            rename_metadata_fits(&content, "missing", "Whatever"),
            "an unknown layer keeps the existing dispatch error"
        );
        content.layers = vec![layer("a", "A".to_owned())];
        assert!(rename_metadata_fits(&content, "a", "Shorter"));
        content.layers = (0..18)
            .map(|i| layer(&format!("l{i}"), "A".repeat(60_000)))
            .collect();
        assert!(
            !rename_metadata_fits(&content, "l0", &"B".repeat(60_000)),
            "eighteen 60,000-byte names exceed the metadata budget"
        );
    }

    #[test]
    fn state_binding_sorts_before_the_pixel_array() {
        // Red: the state result listed session_generation after render_bytes,
        // so an oversized frame lost the binding in the salvaged prefix.
        // Green: a first-sorting key carries the binding bytes into that prefix.
        let plain = json!({
            "document_id": "doc-7",
            "document_version": 9,
            "dirty": false,
            "render_bytes": [0, 0],
            "session_generation": 4,
        });
        let before = plain.to_string();
        assert!(
            before.find("\"session_generation\"").unwrap()
                > before.find("\"render_bytes\"").unwrap()
        );
        let ordered = json!({
            "binding": ordered_state_binding("doc-7", 9, 4),
            "render_bytes": [0, 0],
        })
        .to_string();
        for key in ["document_id", "document_version", "session_generation"] {
            assert!(
                ordered.find(&format!("\"{key}\"")).unwrap()
                    < ordered.find("\"render_bytes\"").unwrap()
            );
        }
        let source = include_str!("agent_bridge.rs");
        let state_arm = source
            .split("\"state\" => {")
            .nth(1)
            .expect("state arm")
            .split("\"set_layer_visibility\" | \"set-layer-visibility\" => {")
            .next()
            .expect("arm body");
        let binding = state_arm
            .find("\"binding\": ordered_state_binding")
            .expect("binding key");
        let pixels = state_arm
            .find("\"render_bytes\": render_bytes")
            .expect("render bytes key");
        assert!(binding < pixels);
    }

    #[test]
    fn selection_arms_take_the_no_history_seam() {
        // RED before fix: Select All, Clear, SetSelection and Invert went
        // through apply_layer_command, which marked history dirty even though
        // core commits no entry for those arms. A view-only selection change
        // made a freshly imported raster ask to be saved.
        // GREEN: the four arms use the shared command seam with mark_dirty
        // false; history commands stay on the marker path.
        assert!(is_selection_only_command(&Command::SelectAll));
        assert!(is_selection_only_command(&Command::ClearSelection));
        assert!(is_selection_only_command(&Command::InvertSelection));
        assert!(is_selection_only_command(&Command::SetSelection {
            selection: SelectionState {
                x: 0.0,
                y: 0.0,
                width: 1.0,
                height: 1.0,
                angle: 0.0,
                shape: None,
                inverted: None,
            },
        }));
        assert!(!is_selection_only_command(&Command::Rename {
            id: "l".to_owned(),
            name: "n".to_owned(),
        }));
        let source = include_str!("agent_bridge.rs");
        let body = source
            .split("fn apply_layer_command(")
            .nth(1)
            .expect("apply_layer_command")
            .split("pub(crate) fn handle_bridge_request")
            .next()
            .expect("command body");
        let seam = body
            .find("self.apply_core_command(doc_id, command, false, cx)")
            .expect("selection seam");
        let dirty = body.find("mark_history_dirty").expect("history marker");
        assert!(
            seam < dirty,
            "the no-history branch must precede the marker"
        );
    }

    #[test]
    fn adjustment_requests_are_normalized_before_comparison() {
        // RED before fix: a 150 brightness request was compared with the saved
        // 100, so core clamped on write and the bridge reported a history edit
        // that saved no new value.
        // GREEN: compare and dispatch core's clamped value; a 90 request
        // against 100 still counts as a change.
        let clamped = normalized_adjustment(150.0, -200.0, 40.0);
        assert_eq!(clamped.brightness, 100.0);
        assert_eq!(clamped.contrast, -100.0);
        assert_eq!(clamped.saturation, 40.0);
        let changed = normalized_adjustment(90.0, 100.0, 40.0);
        assert_ne!(clamped, changed);
        let source = include_str!("agent_bridge.rs");
        let arm = source
            .split("\"set_layer_adjustment\" | \"set-layer-adjustment\" => {")
            .nth(1)
            .expect("adjustment arm")
            .split("\"clear_layer_adjustment\" | \"clear-layer-adjustment\" => {")
            .next()
            .expect("arm body");
        let normalized = arm
            .find("let adjustment = normalized_adjustment")
            .expect("normalization");
        let compared = arm.find("let unchanged").expect("no-op compare");
        let dispatch = arm.find("Command::SetAdjustment").expect("dispatch");
        assert!(normalized < compared && compared < dispatch);
        // A saved flag can disagree with the values. The no-op compare must
        // include it, or the stale flag survives a write that reports unchanged.
        assert!(
            arm.contains("layer[\"has_adjustments\"] == json!(adjusted)"),
            "set must compare the derived flag"
        );
        let clear_arm = source
            .split("\"clear_layer_adjustment\" | \"clear-layer-adjustment\" => {")
            .nth(1)
            .expect("clear arm")
            .split("Command::SetAdjustment")
            .next()
            .expect("clear arm body");
        assert!(
            clear_arm.contains("layer[\"has_adjustments\"] == json!(false)"),
            "clear must require the flag to be false"
        );
    }

    #[test]
    fn reorder_projection_pins_background_and_reports_real_moves() {
        // RED before fix: only index == to was a no-op, so moving a layer below
        // the pinned Background reported changed:true although core saved the
        // same order.
        // GREEN: project core's order first, reject Background moves, and
        // dispatch only when the saved order really changes.
        let stack = json!([
            {"layer_id": "a"},
            {"layer_id": "bg"},
        ]);
        let current: Vec<&str> = stack
            .as_array()
            .expect("stack")
            .iter()
            .map(|layer| layer["layer_id"].as_str().expect("id"))
            .collect();
        let layers = stack.as_array().expect("stack");
        // A is already directly above the Background; asking for its index
        // leaves core's saved order unchanged.
        assert_eq!(
            projected_reorder_order(layers, 0, 1, Some("bg")),
            Some(current.clone())
        );
        // A real move changes the projection and must dispatch.
        let movable_stack = json!([
            {"layer_id": "a"},
            {"layer_id": "b"},
            {"layer_id": "bg"},
        ]);
        assert_eq!(
            projected_reorder_order(movable_stack.as_array().expect("stack"), 0, 1, Some("bg")),
            Some(vec!["b", "a", "bg"])
        );
        // Core refuses to move the Background at all.
        assert!(projected_reorder_order(layers, 1, 0, Some("bg")).is_none());
        let source = include_str!("agent_bridge.rs");
        let arm = source
            .split("\"reorder_layer\" | \"reorder-layer\" => {")
            .nth(1)
            .expect("reorder arm")
            .split("\"set_layer_adjustment\" | \"set-layer-adjustment\" => {")
            .next()
            .expect("arm body");
        let projected = arm
            .find("projected_reorder_order(&layers, index, to as usize, background_id.as_deref())")
            .expect("order projection");
        let compared = arm.find("let unchanged").expect("no-op compare");
        assert!(projected < compared);
    }
}
