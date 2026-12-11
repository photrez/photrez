use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{RecvTimeoutError, Sender, channel};
use std::thread;
use std::time::Instant;

use serde_json::{Value, json};

use super::error::error;
use super::session::BridgeRequest;
use super::{
    MAX_REQUEST_BYTES, POLL_INTERVAL, READ_SLICE, REPLY_TIMEOUT, REQUEST_TIMEOUT, RESPONSE_TIMEOUT,
};
/// Read one request line under an absolute deadline and a byte ceiling.
/// Returns `None` on timeout, oversize input, cancellation, or invalid UTF-8.
pub(super) fn read_request_line(mut stream: &TcpStream, cancel: &AtomicBool) -> Option<String> {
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
pub(super) fn challenge_proof(token: &str, nonce: &str) -> String {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    let mut hasher = DefaultHasher::new();
    token.hash(&mut hasher);
    nonce.hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

pub(super) fn handle_connection(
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

pub(super) fn serve(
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
