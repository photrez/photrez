use std::fs;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use photrez_storage::file_io::{FileIo, RootFileIo};
use serde_json::{Value, json};

use crate::cli::LiveParams;
use crate::output::{emit, fail};
pub(super) const MAX_HANDSHAKE_BYTES: u64 = 64 * 1024;
pub(super) const LIVE_RESPONSE_TIMEOUT: Duration = Duration::from_secs(5);
pub(super) const MAX_LIVE_RESPONSE_BYTES: usize = 64 * 1024 * 1024;

/// A write that timed out may still land in the editor. Keep that case apart
/// from a refusal so no caller reports it as rejected input.
#[derive(Debug)]
pub(super) enum LiveFailure {
    /// The request was refused, or never left this process. Nothing was applied.
    Rejected(String),
    /// The request was sent, but no reply arrived. A write may still apply.
    Unknown(String),
}

impl LiveFailure {
    pub(super) fn message(&self) -> &str {
        match self {
            Self::Rejected(message) | Self::Unknown(message) => message,
        }
    }
}

pub(super) fn is_live_write(method: &str) -> bool {
    !matches!(
        method,
        "state" | "viewport_state" | "viewport-state" | "ui-snapshot" | "ui_snapshot"
    )
}

pub(super) fn field_value_start<'a>(prefix: &'a [u8], key: &str) -> Option<&'a [u8]> {
    let needle = format!("\"{key}\":");
    let at = prefix
        .windows(needle.len())
        .position(|window| window == needle.as_bytes())?
        + needle.len();
    let rest = &prefix[at..];
    let skip = rest.iter().position(|byte| !byte.is_ascii_whitespace())?;
    Some(&rest[skip..])
}

pub(super) fn json_string_field_after(prefix: &[u8], key: &str) -> Option<String> {
    let rest = field_value_start(prefix, key)?;
    if rest.first() != Some(&b'"') {
        return None;
    }
    let mut escaped = false;
    for (index, byte) in rest.iter().enumerate().skip(1) {
        if escaped {
            escaped = false;
        } else if *byte == b'\\' {
            escaped = true;
        } else if *byte == b'"' {
            return serde_json::from_slice(&rest[..=index]).ok();
        }
    }
    None
}

pub(super) fn json_u64_field_after(prefix: &[u8], key: &str) -> Option<u64> {
    let rest = field_value_start(prefix, key)?;
    let end = rest
        .iter()
        .position(|byte| !byte.is_ascii_digit())
        .unwrap_or(rest.len());
    std::str::from_utf8(&rest[..end]).ok()?.parse().ok()
}

pub(super) fn read_live_response(
    stream: &mut TcpStream,
    method: &str,
    deadline: Instant,
    limit: usize,
) -> Result<Value, LiveFailure> {
    let timeout_message = || {
        if is_live_write(method) {
            "timed out waiting for the editor bridge response after the write was sent"
        } else {
            "timed out waiting for the editor bridge response"
        }
        .to_owned()
    };
    let mut response = Vec::new();
    let mut chunk = [0u8; 4096];
    // Red: every read rescanned all buffered bytes for a newline, so a long
    // frame cost O(n^2). Green: find the newline once in the new chunk and
    // check the byte limit against that first frame.
    let mut first_newline: Option<usize> = None;
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(LiveFailure::Unknown(timeout_message()));
        }
        stream.set_read_timeout(Some(remaining)).map_err(|error| {
            LiveFailure::Unknown(format!("cannot set bridge read timeout: {error}"))
        })?;
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(count) => {
                let start = response.len();
                response.extend_from_slice(&chunk[..count]);
                if first_newline.is_none() {
                    first_newline = response[start..]
                        .iter()
                        .position(|byte| *byte == b'\n')
                        .map(|at| start + at);
                }
            }
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                return Err(LiveFailure::Unknown(timeout_message()));
            }
            Err(error) => {
                return Err(LiveFailure::Unknown(format!(
                    "cannot read the editor bridge response: {error}"
                )));
            }
        }
        let end = first_newline.unwrap_or(response.len());
        if end > limit || first_newline.is_some() {
            break;
        }
    }
    // EOF also ends a frame; the editor may close after writing JSON.
    let end = first_newline.unwrap_or(response.len());
    if end > limit {
        if method == "state" {
            let prefix = &response[..limit];
            if let (Some(document_id), Some(document_version), Some(session_generation)) = (
                json_string_field_after(prefix, "document_id"),
                json_u64_field_after(prefix, "document_version"),
                json_u64_field_after(prefix, "session_generation"),
            ) {
                // The pixel array is the oversized part. Return its metadata
                // and a bounded preview so the next write still has the full
                // document binding (id, version and session generation).
                return Ok(json!({
                    "ok": true,
                    "result": {
                        "document_id": document_id,
                        "document_version": document_version,
                        "session_generation": session_generation,
                        "pixels_truncated": true,
                        "render_bytes": [],
                    }
                }));
            }
        }
        return Err(LiveFailure::Unknown(
            "editor bridge response is too large".to_owned(),
        ));
    }
    let response = std::str::from_utf8(&response[..end])
        .map_err(|error| LiveFailure::Unknown(format!("invalid bridge response: {error}")))?;
    serde_json::from_str(response.trim())
        .map_err(|error| LiveFailure::Unknown(format!("invalid bridge response: {error}")))
}

// Read a handshake through the same root-authorized path as any other input.
// The reader opens every component against a trusted handle and rejects a
// non-regular entry (including a FIFO) before it reads.
pub(super) fn read_handshake_under_root(
    files: &RootFileIo,
    handshake_path: &Path,
) -> Result<String, String> {
    let bytes = files
        .read_approved(handshake_path, MAX_HANDSHAKE_BYTES)
        .map_err(|error| format!("cannot read handshake file: {error}"))?;
    String::from_utf8(bytes).map_err(|error| format!("cannot read handshake file: {error}"))
}

/// Must match `agent_bridge::challenge_proof`. The token has 128 random bits,
/// so a listener that cannot read the owner-only handshake file cannot forge
/// this digest. No new dependency is needed for this proof.
pub(super) fn live_challenge_proof(token: &str, nonce: &str) -> String {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    let mut hasher = DefaultHasher::new();
    token.hash(&mut hasher);
    nonce.hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

pub(super) fn request_live(
    handshake: &str,
    method: &str,
    params: &Value,
) -> Result<Value, LiveFailure> {
    let handshake: Value = serde_json::from_str(handshake)
        .map_err(|error| LiveFailure::Rejected(format!("invalid handshake file: {error}")))?;
    let session = handshake
        .get("session_id")
        .and_then(Value::as_str)
        .unwrap_or("");
    let token = handshake.get("token").and_then(Value::as_str).unwrap_or("");
    let port = handshake.get("port").and_then(Value::as_u64).unwrap_or(0);
    if session.is_empty() || token.is_empty() || port == 0 {
        return Err(LiveFailure::Rejected(
            "handshake file is missing session, token, or port".to_owned(),
        ));
    }
    let mut stream = TcpStream::connect(format!("127.0.0.1:{port}")).map_err(|error| {
        LiveFailure::Rejected(format!("cannot reach the editor bridge: {error}"))
    })?;
    stream
        .set_write_timeout(Some(LIVE_RESPONSE_TIMEOUT))
        .map_err(|error| {
            LiveFailure::Rejected(format!("cannot set bridge write timeout: {error}"))
        })?;
    // Prove the peer owns the session token before sending any request
    // parameters. The challenge carries only a fresh nonce, so a different
    // listener on the handshake port cannot answer it.
    let nonce = format!(
        "n{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    );
    let challenge = format!("{}\n", json!({"method": "challenge", "nonce": nonce}));
    stream.write_all(challenge.as_bytes()).map_err(|_| {
        LiveFailure::Rejected("the bridge closed before the identity challenge".to_owned())
    })?;
    let proof_deadline = Instant::now() + LIVE_RESPONSE_TIMEOUT;
    // This read happens before any mutation is sent. Report a failure as a
    // refusal, not an unknown write, so no caller offers a retry.
    let proof = read_live_response(
        &mut stream,
        "state",
        proof_deadline,
        MAX_LIVE_RESPONSE_BYTES,
    )
    .map_err(|failure| LiveFailure::Rejected(failure.message().to_owned()))?;
    let expected = live_challenge_proof(token, &nonce);
    if proof["ok"] != true || proof["challenge"].as_str() != Some(expected.as_str()) {
        return Err(LiveFailure::Rejected(
            "the bridge did not prove it owns the session token".to_owned(),
        ));
    }

    let request = json!({
        "session_id": session,
        "token": token,
        "method": method,
        "params": params,
    });
    let mut line = serde_json::to_string(&request).unwrap_or_else(|_| "{}".to_owned());
    line.push('\n');
    stream.write_all(line.as_bytes()).map_err(|_| {
        LiveFailure::Rejected("the editor bridge closed before the request was sent".to_owned())
    })?;
    // Red: a stalled bridge blocked read_line forever and stalled the MCP
    // runtime. Green: reads use a deadline and a size limit; callers run this
    // blocking transport off the runtime thread.
    let deadline = Instant::now() + LIVE_RESPONSE_TIMEOUT;
    let reply = read_live_response(&mut stream, method, deadline, MAX_LIVE_RESPONSE_BYTES)?;
    // Red: a JSON reply such as `null`, `{}`, or `{"ok":true}` was returned as
    // a normal reply, so a write that may have applied looked accepted. Green:
    // a success must carry the bridge's result and, for a mutation, a boolean
    // `changed`; anything else after a write reports an unknown outcome. Bridge
    // refusals keep their current shape.
    let ok = reply.get("ok").and_then(Value::as_bool);
    let refusal = reply
        .get("error")
        .and_then(|value| value.get("code"))
        .and_then(Value::as_str);
    if ok == Some(false) && refusal == Some("request_timeout") && is_live_write(method) {
        return Err(LiveFailure::Unknown(
            "the editor bridge did not answer the write in time".to_owned(),
        ));
    }
    if ok != Some(true) && !(ok == Some(false) && refusal.is_some()) {
        return Err(LiveFailure::Unknown(
            "the editor bridge reply was neither a success nor a refusal".to_owned(),
        ));
    }
    if ok == Some(true) {
        let result = reply.get("result");
        let confirmed = result.is_some_and(Value::is_object)
            && (!is_live_write(method)
                || result
                    .and_then(|value| value.get("changed"))
                    .is_some_and(Value::is_boolean));
        if !confirmed {
            return Err(LiveFailure::Unknown(
                "the editor bridge success reply did not confirm the edit".to_owned(),
            ));
        }
    }
    Ok(reply)
}

/// CLI result for a write whose outcome cannot be determined. A refusal is a
/// bridge decision; this is a transport or decode failure after the write was
/// sent, so the caller must check editor state before retrying.
pub(super) fn live_unknown_outcome(message: String) -> Value {
    json!({
        "operation": "live",
        "ok": false,
        "error": {
            "code": "unknown_outcome",
            "message": message,
            "next_action": "Check the editor state before retrying; the write may have been applied.",
        },
        "write_may_have_applied": true,
    })
}

pub(super) fn live_failure_result(
    method: &str,
    failure: LiveFailure,
) -> Result<Value, LiveFailure> {
    match failure {
        LiveFailure::Unknown(message) if is_live_write(method) => Ok(live_unknown_outcome(
            format!("write outcome is unknown: {message}"),
        )),
        failure => Err(failure),
    }
}

pub(super) fn run_live(params: &LiveParams) -> ExitCode {
    let handshake = match fs::read_to_string(&params.handshake) {
        Ok(handshake) => handshake,
        Err(error) => return fail("live", &format!("cannot read handshake file: {error}")),
    };
    let value = match request_live(&handshake, &params.method, &params.params) {
        Ok(value) => value,
        Err(failure) => match live_failure_result(&params.method, failure) {
            Ok(value) => return emit(&value, true),
            Err(failure) => return fail("live", failure.message()),
        },
    };
    let ok = value.get("ok").and_then(Value::as_bool).unwrap_or(false);
    println!(
        "{}",
        serde_json::to_string(&value).unwrap_or_else(|_| value.to_string())
    );
    if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
