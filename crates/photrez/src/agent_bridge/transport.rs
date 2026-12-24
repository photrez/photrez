use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{RecvTimeoutError, Sender, channel};
use std::thread;
use std::time::Instant;

const MAX_CONCURRENT_CONNECTIONS: usize = 4;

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

/// Keyed HMAC-SHA256 proof that the loopback peer owns the session token.
pub(super) fn challenge_proof(token: &str, nonce: &str) -> String {
    photrez_core::bridge_auth::challenge_proof(token, nonce)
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

struct WorkerSlot {
    active: Arc<AtomicUsize>,
}

impl WorkerSlot {
    fn try_acquire(active: &Arc<AtomicUsize>, limit: usize) -> Option<Self> {
        let mut current = active.load(Ordering::Acquire);
        loop {
            if current >= limit {
                return None;
            }
            match active.compare_exchange_weak(
                current,
                current + 1,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => {
                    return Some(Self {
                        active: Arc::clone(active),
                    });
                }
                Err(observed) => current = observed,
            }
        }
    }
}

impl Drop for WorkerSlot {
    fn drop(&mut self) {
        self.active.fetch_sub(1, Ordering::Release);
    }
}

pub(super) fn serve(
    listener: TcpListener,
    cancel: Arc<AtomicBool>,
    requests: Sender<BridgeRequest>,
    token: String,
) {
    let _ = listener.set_nonblocking(true);
    let active = Arc::new(AtomicUsize::new(0));
    while !cancel.load(Ordering::Relaxed) {
        match listener.accept() {
            Ok((stream, _)) => {
                let Some(slot) = WorkerSlot::try_acquire(&active, MAX_CONCURRENT_CONNECTIONS)
                else {
                    drop(stream);
                    continue;
                };
                let requests = requests.clone();
                let cancel = Arc::clone(&cancel);
                let token = token.clone();
                thread::spawn(move || {
                    let _slot = slot;
                    handle_connection(stream, requests, &cancel, &token);
                });
            }
            Err(ref kind) if kind.kind() == std::io::ErrorKind::WouldBlock => {
                thread::sleep(POLL_INTERVAL);
            }
            Err(_) => break,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{MAX_CONCURRENT_CONNECTIONS, WorkerSlot, serve};
    use std::io::{BufRead, BufReader, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::mpsc::channel;
    use std::thread;
    use std::time::Duration;

    #[test]
    fn worker_slot_bounds_concurrency_and_releases_on_drop() {
        let active = Arc::new(AtomicUsize::new(0));
        let slots: Vec<WorkerSlot> = (0..MAX_CONCURRENT_CONNECTIONS)
            .map(|_| WorkerSlot::try_acquire(&active, MAX_CONCURRENT_CONNECTIONS).expect("slot"))
            .collect();
        assert!(WorkerSlot::try_acquire(&active, MAX_CONCURRENT_CONNECTIONS).is_none());
        drop(slots);
        assert!(WorkerSlot::try_acquire(&active, MAX_CONCURRENT_CONNECTIONS).is_some());
    }

    #[test]
    fn stalled_connection_does_not_block_concurrent_challenge() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let addr = listener.local_addr().expect("local addr");
        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, _rx) = channel();
        let serve_cancel = Arc::clone(&cancel);
        let server = thread::spawn(move || serve(listener, serve_cancel, tx, "tok".to_owned()));

        // Open a stalled client that sends one byte without a newline.
        let mut stalled = TcpStream::connect(addr).expect("stalled connect");
        stalled.write_all(b"{").expect("stalled write");

        // A second client must still complete a challenge immediately.
        let mut client = TcpStream::connect(addr).expect("client connect");
        client
            .set_read_timeout(Some(Duration::from_millis(500)))
            .expect("read timeout");
        client
            .write_all(b"{\"method\":\"challenge\",\"nonce\":\"abc\"}\n")
            .expect("challenge write");
        let mut line = String::new();
        BufReader::new(client)
            .read_line(&mut line)
            .expect("challenge reply must not wait on stalled peer");
        let parsed: serde_json::Value = serde_json::from_str(&line).expect("json reply");
        assert_eq!(parsed["ok"], true);
        assert_eq!(
            parsed["challenge"].as_str(),
            Some(photrez_core::bridge_auth::challenge_proof("tok", "abc").as_str())
        );

        cancel.store(true, Ordering::Relaxed);
        drop(stalled);
        let _ = server.join();
    }
}
