use crate::cli::*;
use crate::destructive;
use crate::fields::*;
use crate::live::*;
use crate::output::*;
use crate::resources::*;
use crate::schema::*;
use crate::spec::*;

use photrez_agent::agent::OperationError;
use photrez_storage::file_io::RootFileIo;

use std::fs;
use std::io::Write;
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use cap_std::fs::Dir;
use serde_json::{Map, Value, json};

use super::*;
use std::io::{BufRead, BufReader};
use std::net::TcpListener;
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};

/// Exclusive temp workspace that cleans up even when an assertion fails.
pub(crate) struct TestWorkspace(PathBuf);

impl TestWorkspace {
    pub(crate) fn new(label: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let path =
            std::env::temp_dir().join(format!("photrez-{label}-{}-{nanos:x}", std::process::id()));
        fs::create_dir(&path).expect("exclusive test workspace");
        Self(fs::canonicalize(&path).expect("canonical workspace"))
    }

    pub(crate) fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TestWorkspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn reply_server(bytes: Vec<u8>) -> (u16, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind test listener");
    let port = listener.local_addr().expect("local address").port();
    let handle = thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept test client");
        stream.write_all(&bytes).expect("write test reply");
    });
    (port, handle)
}

const TEST_LIVE_TOKEN: &str = "[REDACTED:API key param]";

// A fake bridge that proves the challenge, then answers the mutation. The
// proof algorithm mirrors the editor bridge so the client proceeds to send
// the request before this server writes the chosen reply.
fn proving_reply_server(second_reply: Vec<u8>) -> (u16, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind test listener");
    let port = listener.local_addr().expect("local address").port();
    let handle = thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept test client");
        let mut reader = BufReader::new(stream.try_clone().expect("clone test stream"));
        let mut challenge = String::new();
        reader.read_line(&mut challenge).expect("read challenge");
        let frame: Value = serde_json::from_str(challenge.trim()).expect("challenge json");
        assert_eq!(frame["method"], "challenge");
        let nonce = frame["nonce"].as_str().expect("challenge nonce");
        let proof = live_challenge_proof(TEST_LIVE_TOKEN, nonce);
        writeln!(stream, "{}", json!({"ok": true, "challenge": proof}))
            .expect("write challenge reply");
        let mut request = String::new();
        let _ = reader.read_line(&mut request);
        assert!(!request.is_empty(), "client must send the request");
        stream.write_all(&second_reply).expect("write second reply");
    });
    (port, handle)
}

/// A proof-capable bridge that accepts `count` mutations, records each
/// request, then closes without a reply. The client must classify the sent
/// writes as unknown, not as rejected input.
fn proving_lost_reply_server(count: usize) -> (u16, thread::JoinHandle<Vec<Value>>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind test listener");
    let port = listener.local_addr().expect("local address").port();
    let handle = thread::spawn(move || {
        let mut requests = Vec::new();
        for _ in 0..count {
            let (mut stream, _) = listener.accept().expect("accept test client");
            let mut reader = BufReader::new(stream.try_clone().expect("clone test stream"));
            let mut challenge = String::new();
            reader.read_line(&mut challenge).expect("read challenge");
            let frame: Value = serde_json::from_str(challenge.trim()).expect("challenge json");
            assert_eq!(frame["method"], "challenge");
            let nonce = frame["nonce"].as_str().expect("challenge nonce");
            let proof = live_challenge_proof(TEST_LIVE_TOKEN, nonce);
            writeln!(stream, "{}", json!({"ok": true, "challenge": proof}))
                .expect("write challenge reply");
            let mut request = String::new();
            reader.read_line(&mut request).expect("read request");
            requests.push(serde_json::from_str(request.trim()).expect("request json"));
            // Close with no reply so the client sees the lost write.
        }
        requests
    });
    (port, handle)
}

/// RED before fix: request_live sent session params to any listener on the
/// handshake port. GREEN: it challenges first and sends nothing when the
/// peer cannot prove it knows the token.
#[test]
fn live_call_rejects_an_unproven_peer_before_sending_params() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind test listener");
    let port = listener.local_addr().expect("local address").port();
    let server = thread::spawn(move || {
        let (stream, _) = listener.accept().expect("accept test client");
        let mut reader = BufReader::new(stream.try_clone().expect("clone test stream"));
        let mut challenge = String::new();
        reader.read_line(&mut challenge).expect("read challenge");
        assert_eq!(
            serde_json::from_str::<Value>(challenge.trim()).expect("challenge json")["method"],
            "challenge"
        );
        let mut stream = stream;
        writeln!(stream, "{}", json!({"ok": true, "challenge": "wrong"}))
            .expect("write forged proof");
        stream
            .set_read_timeout(Some(Duration::from_millis(200)))
            .expect("set test read timeout");
        let mut params = String::new();
        let _ = reader.read_line(&mut params);
        params
    });
    let handshake = json!({"session_id": "s", "token": "token-abc", "port": port}).to_string();
    let error = request_live(&handshake, "state", &json!({})).expect_err("peer is rejected");
    assert!(matches!(error, LiveFailure::Rejected(_)), "{error:?}");
    let params = server.join().expect("test server");
    assert!(
        params.is_empty(),
        "must not send request params to an unproven peer"
    );
}

/// RED before fix: a reply of `{}` parsed as JSON and was returned as a
/// normal reply, so a sent write looked accepted. GREEN: request_live
/// turns an unrecognised reply into Unknown; callers then report
/// unknown_outcome with write_may_have_applied.
#[test]
fn live_write_with_an_unrecognised_reply_is_unknown() {
    let (port, server) = proving_reply_server(b"{}\n".to_vec());
    let handshake = json!({"session_id": "s", "token": TEST_LIVE_TOKEN, "port": port}).to_string();
    let failure = request_live(&handshake, "select_all", &json!({}))
        .expect_err("an unrecognised reply is not a success");
    assert!(matches!(failure, LiveFailure::Unknown(_)), "{failure:?}");
    server.join().expect("test server");
}

/// A real bridge refusal keeps its response shape. The new reply check
/// must not convert it into an unknown outcome.
#[test]
fn live_bridge_refusal_is_returned_as_a_reply() {
    let reply = b"{\"ok\":false,\"error\":{\"code\":\"version_conflict\",\"message\":\"stale\"}}\n";
    let (port, server) = proving_reply_server(reply.to_vec());
    let handshake = json!({"session_id": "s", "token": TEST_LIVE_TOKEN, "port": port}).to_string();
    let value = request_live(&handshake, "select_all", &json!({}))
        .expect("a bridge refusal is a normal reply");
    assert_eq!(value["error"]["code"], "version_conflict");
    server.join().expect("test server");
}

/// RED before fix: `{"ok":true}` after a write was returned as a normal
/// reply although it carried no result confirming the edit. GREEN: an
/// incomplete success becomes Unknown, so callers report unknown_outcome.
#[test]
fn live_write_success_without_a_result_is_unknown() {
    let (port, server) = proving_reply_server(b"{\"ok\":true}\n".to_vec());
    let handshake = json!({"session_id": "s", "token": TEST_LIVE_TOKEN, "port": port}).to_string();
    let failure = request_live(&handshake, "select_all", &json!({}))
        .expect_err("a success without a result is not confirmed");
    assert!(matches!(failure, LiveFailure::Unknown(_)), "{failure:?}");
    server.join().expect("test server");
}

/// RED before fix: a result object without `changed` was accepted for a
/// mutation. GREEN: the bridge's edit result must include the boolean.
#[test]
fn live_write_success_without_changed_is_unknown() {
    let (port, server) = proving_reply_server(b"{\"ok\":true,\"result\":{}}\n".to_vec());
    let handshake = json!({"session_id": "s", "token": TEST_LIVE_TOKEN, "port": port}).to_string();
    let failure = request_live(&handshake, "select_all", &json!({}))
        .expect_err("a mutation without changed is not confirmed");
    assert!(matches!(failure, LiveFailure::Unknown(_)), "{failure:?}");
    server.join().expect("test server");
}

/// A complete success still passes; the stricter check must not reject the
/// reply shape the bridge actually publishes for a mutation.
#[test]
fn live_write_with_a_complete_result_is_a_reply() {
    let reply = b"{\"ok\":true,\"result\":{\"changed\":true,\"document_version\":1}}\n";
    let (port, server) = proving_reply_server(reply.to_vec());
    let handshake = json!({"session_id": "s", "token": TEST_LIVE_TOKEN, "port": port}).to_string();
    let value = request_live(&handshake, "select_all", &json!({}))
        .expect("a confirmed mutation is a normal reply");
    assert_eq!(value["result"]["changed"], true);
    server.join().expect("test server");
}

/// RED before fix: `std::env::args()` panicked on a non-Unicode argument.
/// GREEN: collection returns an error that `main` reports normally.
#[test]
fn non_unicode_argument_is_an_error_not_a_panic() {
    #[cfg(unix)]
    let invalid = {
        use std::os::unix::ffi::OsStringExt;
        std::ffi::OsString::from_vec(vec![0xff])
    };
    #[cfg(windows)]
    let invalid = {
        use std::os::windows::ffi::OsStringExt;
        std::ffi::OsString::from_wide(&[0xd800])
    };
    assert!(
        collect_args(vec![invalid]).is_err(),
        "a non-Unicode argument must not panic"
    );
    let valid: Vec<_> = ["photrez-agent", "--help"]
        .into_iter()
        .map(std::ffi::OsString::from)
        .collect();
    assert_eq!(
        collect_args(valid).expect("Unicode arguments pass"),
        vec!["photrez-agent", "--help"]
    );
}

/// RED before fix: a failure while reading the proof was Unknown, so a
/// write reported unknown_outcome although nothing was sent. GREEN: proof
/// failures are Rejected; only failures after the mutation stays Unknown.
#[test]
fn live_proof_read_failure_is_rejected_before_any_write() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind test listener");
    let port = listener.local_addr().expect("local address").port();
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept test client");
        let mut reader = BufReader::new(stream.try_clone().expect("clone test stream"));
        let mut challenge = String::new();
        reader.read_line(&mut challenge).expect("read challenge");
        stream
            .write_all(b"not-json\n")
            .expect("write malformed challenge reply");
        stream
            .set_read_timeout(Some(Duration::from_millis(200)))
            .expect("set test read timeout");
        let mut request = String::new();
        let _ = reader.read_line(&mut request);
        request
    });
    let handshake = json!({"session_id": "s", "token": TEST_LIVE_TOKEN, "port": port}).to_string();
    let failure = request_live(&handshake, "select_all", &json!({}))
        .expect_err("a malformed proof reply is rejected");
    assert!(matches!(failure, LiveFailure::Rejected(_)), "{failure:?}");
    let request = server.join().expect("test server");
    assert!(
        request.is_empty(),
        "no mutation request may be sent before a valid proof"
    );
}

/// RED proof: `is_optional_field` marked every shared field name optional,
/// so the MCP schema advertised `entry_id` and `source` as optional although
/// the runtime rejects requests without them. Green: only the token stays
/// optional, preserving its dedicated confirmation_required response.
#[test]
fn destructive_schema_requires_operation_fields_but_not_the_token() {
    fn spec(tool: &str) -> &'static Spec {
        SPECS
            .iter()
            .find(|candidate| candidate.tool == tool)
            .expect("spec exists")
    }
    fn required(schema: &Map<String, Value>) -> Vec<&str> {
        schema["required"]
            .as_array()
            .expect("required array")
            .iter()
            .filter_map(Value::as_str)
            .collect()
    }

    let restore = schema_for(spec("restore_quarantine"));
    assert!(required(&restore).contains(&"entry_id"));

    let overwrite = schema_for(spec("overwrite_file"));
    assert!(required(&overwrite).contains(&"source"));

    for tool in ["delete_file", "overwrite_file"] {
        let schema = schema_for(spec(tool));
        assert!(!required(&schema).contains(&"confirmation_token"));
    }
}

#[test]
fn f_opt_bool_defaults_only_when_the_key_is_absent() {
    // Red: an explicit null defaulted like an absent key, so a provided
    // null could reach the destructive default.
    let mut fields = Map::new();
    fields.insert("delete_cropped_pixels".to_owned(), Value::Null);
    assert!(f_opt_bool(&fields, "delete_cropped_pixels").is_err());

    // Green: absence defaults; explicit false and its CLI string stay false.
    assert_eq!(f_opt_bool(&Map::new(), "delete_cropped_pixels"), Ok(None));
    fields.insert("delete_cropped_pixels".to_owned(), json!(false));
    assert_eq!(
        f_opt_bool(&fields, "delete_cropped_pixels"),
        Ok(Some(false))
    );
    fields.insert("delete_cropped_pixels".to_owned(), json!("false"));
    assert_eq!(
        f_opt_bool(&fields, "delete_cropped_pixels"),
        Ok(Some(false))
    );
    fields.insert("delete_cropped_pixels".to_owned(), json!(true));
    assert_eq!(f_opt_bool(&fields, "delete_cropped_pixels"), Ok(Some(true)));
}

#[test]
fn unknown_tool_arguments_are_rejected_before_defaults_apply() {
    // Red: the singular delete_cropped_pixel key was ignored, so the
    // crop fell back to discarding pixels the caller asked to keep.
    // Green: undeclared keys are refused by name; declared keys pass.
    let mut fields = Map::new();
    fields.insert("path".to_owned(), json!("in.ptz"));
    fields.insert("output_path".to_owned(), json!("out.ptz"));
    fields.insert("x".to_owned(), json!(0));
    fields.insert("y".to_owned(), json!(0));
    fields.insert("width".to_owned(), json!(10));
    fields.insert("height".to_owned(), json!(10));
    fields.insert("delete_cropped_pixel".to_owned(), json!(false));
    let error = reject_unknown_fields("apply_crop", &fields)
        .expect_err("the singular key is not a declared argument");
    assert!(error.contains("delete_cropped_pixel"), "{error}");
    fields.remove("delete_cropped_pixel");
    fields.insert("delete_cropped_pixels".to_owned(), json!(false));
    assert!(reject_unknown_fields("apply_crop", &fields).is_ok());
    assert!(
        reject_unknown_fields("no_such_tool", &fields).is_ok(),
        "unknown tools keep their existing dispatch error"
    );
}

#[test]
fn f_opt_num_defaults_only_when_the_key_is_absent() {
    // Red: an explicit null returned the same default as an absent key.
    let mut fields = Map::new();
    fields.insert("opacity".to_owned(), Value::Null);
    assert!(f_opt_num(&fields, "opacity").is_err());
    fields.insert("opacity".to_owned(), json!("not-a-number"));
    assert!(f_opt_num(&fields, "opacity").is_err());
    fields.insert("opacity".to_owned(), json!("Infinity"));
    assert!(f_opt_num(&fields, "opacity").is_err());

    // Green: absence defaults; finite JSON numbers and numeric strings work.
    assert_eq!(f_opt_num(&Map::new(), "opacity"), Ok(None));
    fields.insert("opacity".to_owned(), json!(0.5));
    assert_eq!(f_opt_num(&fields, "opacity"), Ok(Some(0.5)));
    fields.insert("opacity".to_owned(), json!("1.25"));
    assert_eq!(f_opt_num(&fields, "opacity"), Ok(Some(1.25)));
}

#[test]
fn read_live_response_holds_the_first_frame_under_the_cap() {
    let first = json!({"ok": true});
    let payload = format!("{}\n{}\n", first, json!({"ok": false}));
    let (port, server) = reply_server(payload.into_bytes());
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect test server");
    server.join().expect("reply server");

    // Red: the loop measured the whole buffer, so trailing frames pushed it
    // over the cap and every read rescanned all bytes for a newline.
    // Green: the cap is checked against the first frame and the newline is
    // remembered from the chunk that carried it.
    let limit = first.to_string().len() + 1;
    let value = read_live_response(
        &mut stream,
        "state",
        Instant::now() + Duration::from_secs(2),
        limit,
    )
    .expect("first frame");
    assert_eq!(value["ok"], true);
}

#[test]
fn oversized_state_response_keeps_the_document_binding() {
    // Red: the fixture put metadata at the result root, but the producer
    // emits a first-sorting `binding` object before the pixel array. A
    // hand-written root-level fixture hid that the salvage helpers read
    // the binding copy from the truncated prefix. Green: the fixture uses
    // the producer's explicit byte order, so the helpers see the same
    // fields the bridge emits before `render_bytes`.
    let mut payload = String::from(
        "{\"ok\":true,\"result\":{\"binding\":{\"document_id\":\"doc-7\",\"document_version\":9,\"session_generation\":4},\"document_id\":\"doc-7\",\"document_version\":9,\"dirty\":false,\"layers\":[],\"selection\":[],\"dimensions\":{\"width\":1,\"height\":1},\"render_bytes\":[",
    );
    let binding_end = payload.find("},\"document_id\"").expect("binding ends");
    for key in ["document_id", "document_version", "session_generation"] {
        assert!(
            payload[..binding_end].contains(&format!("\"{key}\":")),
            "binding carries {key} before the pixel array"
        );
    }
    assert!(
        payload.find("\"render_bytes\"").unwrap() > binding_end,
        "pixel array is emitted after the binding"
    );
    payload.push_str(&"0,".repeat(400));
    payload.push_str("]}}\n");
    let (port, server) = reply_server(payload.into_bytes());
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect test server");
    server.join().expect("reply server");

    // Red: an oversized frame returned "editor bridge response is too
    // large", so the caller never saw document_id or document_version.
    // Green: metadata and a bounded preview stay readable.
    let value = read_live_response(
        &mut stream,
        "state",
        Instant::now() + Duration::from_secs(2),
        128,
    )
    .expect("bounded state frame");
    assert_eq!(value["result"]["document_id"], "doc-7");
    assert_eq!(value["result"]["document_version"], 9);
    assert_eq!(value["result"]["session_generation"], 4);
    assert_eq!(value["result"]["pixels_truncated"], true);
}

#[test]
fn timed_out_write_is_unknown_not_rejected() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind test listener");
    let port = listener.local_addr().expect("local address").port();
    let server = thread::spawn(move || {
        let (_stream, _) = listener.accept().expect("accept test client");
        thread::sleep(Duration::from_millis(400));
    });
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect test server");

    // Red: a timeout surfaced as a plain string and callers mapped it to
    // invalid_params, implying the write was refused. Green: a sent write
    // that times out is an unknown outcome.
    let result = read_live_response(
        &mut stream,
        "select_all",
        Instant::now() + Duration::from_millis(100),
        MAX_LIVE_RESPONSE_BYTES,
    );
    match result {
        Err(LiveFailure::Unknown(message)) => {
            assert!(message.contains("after the write was sent"), "{message}");
        }
        other => panic!("expected an unknown write outcome, got {other:?}"),
    }
    server.join().expect("stall server");
}

#[test]
fn empty_and_incomplete_frames_are_unknown_not_rejected() {
    // RED proof: an empty frame and a truncated JSON frame both reached
    // `serde_json::from_str` and were mapped to Rejected, so a sent write
    // looked like refused input. Green: a transport or decode failure is
    // an unknown outcome.
    for payload in [Vec::new(), b"{\"ok\":true".to_vec()] {
        let (port, server) = reply_server(payload);
        let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect server");
        server.join().expect("reply server");
        let result = read_live_response(
            &mut stream,
            "select_all",
            Instant::now() + Duration::from_secs(2),
            MAX_LIVE_RESPONSE_BYTES,
        );
        match result {
            Err(LiveFailure::Unknown(_)) => {}
            other => panic!("expected an unknown outcome, got {other:?}"),
        }
    }
}

#[test]
fn valid_bridge_refusal_is_not_a_transport_failure() {
    let refusal = json!({"ok": false, "error": {"code": "consent_required"}});
    let (port, server) = reply_server(format!("{refusal}\n").into_bytes());
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect server");
    server.join().expect("reply server");

    // A well-formed refusal is a bridge decision, not a transport failure.
    // It must stay a parseable value with its own error code.
    let value = read_live_response(
        &mut stream,
        "set-layer-visibility",
        Instant::now() + Duration::from_secs(2),
        MAX_LIVE_RESPONSE_BYTES,
    )
    .expect("valid refusal parses");
    assert_eq!(value["error"]["code"], "consent_required");
}

#[test]
fn live_unknown_outcome_json_carries_the_risk_flag() {
    // RED proof: the failure path used `fail("live", ...)`, whose JSON had
    // error.code "invalid_input" and no write_may_have_applied flag.
    // Green: the dedicated payload reports unknown_outcome and the risk.
    let value = live_unknown_outcome("write outcome is unknown: timeout".to_owned());
    assert_eq!(value["error"]["code"], "unknown_outcome");
    assert_eq!(value["write_may_have_applied"], true);
    assert_eq!(value["ok"], false);

    // Real input failures keep fail's invalid_input code.
    let input_failure = OperationError {
        code: "invalid_input",
        message: "bad path".to_owned(),
        next_action: "Check the input and retry.",
    }
    .to_result("live");
    assert_eq!(input_failure["error"]["code"], "invalid_input");
}

#[test]
fn run_live_unknown_write_keeps_nonzero_exit() {
    let (port, server) = proving_lost_reply_server(2);
    let workspace = TestWorkspace::new("live");
    let handshake = workspace.path().join("handshake.json");
    fs::write(
        &handshake,
        json!({"session_id": "s", "token": TEST_LIVE_TOKEN, "port": port}).to_string(),
    )
    .expect("handshake");
    let handshake_text = fs::read_to_string(&handshake).expect("handshake text");
    let params = LiveParams {
        handshake,
        method: "select_all".to_owned(),
        params: json!({}),
    };

    // RED proof: the listener never answered the challenge, so the client
    // rejected the call before sending `select_all`. A nonzero exit from
    // that input error passed the old test. GREEN: the peer proves the
    // token, receives the mutation, then closes without a reply.
    let failure = request_live(&handshake_text, "select_all", &json!({}))
        .expect_err("a lost reply is not a rejection");
    let value = live_failure_result("select_all", failure)
        .expect("sent write loss maps to an unknown outcome");
    assert_eq!(value["error"]["code"], "unknown_outcome");
    assert_eq!(value["write_may_have_applied"], true);

    let code = run_live(&params);
    let requests = server.join().expect("proving server");
    assert_eq!(requests.len(), 2, "both connections were proven");
    for request in &requests {
        assert_eq!(
            request["method"], "select_all",
            "the write reached the bridge"
        );
        assert_eq!(request["session_id"], "s");
    }
    assert_ne!(code, ExitCode::SUCCESS, "nonzero exit is preserved");
}

#[test]
fn live_write_accepts_the_prepared_document_id() {
    // The bridge refuses writes that do not name the document from the
    // last state read. The CLI must carry that id through parse_args.
    let args: Vec<String> = [
        "photrez-agent",
        "live",
        "--handshake",
        "handshake.json",
        "--method",
        "set-layer-visibility",
        "--document-id",
        "doc-9",
        "--expected-version",
        "3",
    ]
    .iter()
    .map(|value| (*value).to_owned())
    .collect();
    let parsed = parse_args(&args).expect("parse live write");
    let live = parsed.live.expect("live params");
    assert_eq!(live.params["document_id"], "doc-9");
    assert_eq!(live.params["expected_version"], 3);
}

/// Red: capabilities reported `protocol` as if negotiated, and the count
/// used every SPEC. Green: the value is labelled as supported, and the
/// count follows the same enabled list as tools/list.
#[test]
fn capabilities_labels_supported_protocol_and_enabled_count() {
    let capabilities = capabilities_resource(&[], &[], false);
    assert_eq!(capabilities["supported_protocol"], "2026-07-28");
    assert!(capabilities.get("protocol").is_none());
    assert_eq!(
        capabilities["operations"],
        (enabled_specs(false).len() + 1) as u64
    );
}

/// RED proof: with `--allow-destructive` the catalog exposed
/// `overwrite_file`, but capabilities claimed only `no-replace`, so a
/// caller could not learn about the confirmed exception. Green: ordinary
/// writes keep `no-replace` and the exception is advertised separately.
#[test]
fn capabilities_advertises_the_confirmed_overwrite_exception() {
    let closed = capabilities_resource(&[], &[], false);
    assert_eq!(closed["write_policy"], "no-replace");
    assert_eq!(closed["write_policy_exception"], "none");

    let open = capabilities_resource(&[], &[], true);
    assert_eq!(open["write_policy"], "no-replace");
    let exception = open["write_policy_exception"]
        .as_str()
        .expect("exception is described");
    assert!(exception.contains("overwrite_file"), "{exception}");
    assert!(exception.contains("prepare_destructive"), "{exception}");
}

/// Red: the catalog listed every SPEC, so it advertised tools hidden from
/// tools/list. Green: catalog and count come from the filtered specs plus
/// live_call that tools/list uses.
#[test]
fn resources_track_enabled_mcp_tools() {
    let hidden = SPECS
        .iter()
        .find(|spec| destructive::is_destructive(spec.tool))
        .expect("a destructive spec exists")
        .tool;
    let catalog = commands_resource(false);
    let tools: Vec<&str> = catalog["commands"]
        .as_array()
        .expect("command array")
        .iter()
        .filter_map(|entry| entry["tool"].as_str())
        .collect();
    assert!(!tools.contains(&hidden), "{hidden} must stay hidden");
    assert!(tools.contains(&LIVE_CALL_TOOL));
    assert_eq!(catalog["count"], (enabled_specs(false).len() + 1) as u64);

    let open = commands_resource(true);
    let open_tools: Vec<&str> = open["commands"]
        .as_array()
        .expect("command array")
        .iter()
        .filter_map(|entry| entry["tool"].as_str())
        .collect();
    assert!(open_tools.contains(&hidden));
}

/// Red: every parse error went through `fail`, which writes a JSON object
/// to stdout; MCP needs stderr. Green: MCP calls are recognised so their
/// argument errors stay off the protocol stream.
#[test]
fn mcp_invocation_is_recognised_from_raw_arguments() {
    let mcp: Vec<String> = ["photrez-agent", "mcp", "--read-root"]
        .iter()
        .map(|value| (*value).to_owned())
        .collect();
    let cli: Vec<String> = ["photrez-agent", "inspect-document", "--read-root"]
        .iter()
        .map(|value| (*value).to_owned())
        .collect();
    assert!(is_mcp_invocation(&mcp));
    assert!(!is_mcp_invocation(&cli));
}

/// Red: the inventory called fs::read_dir on the configured path, so a
/// swapped directory could supply names and sizes. Green: the listing
/// reads through a startup handle and keeps the extension filter.
#[test]
fn documents_resource_uses_the_authorized_handle() {
    let workspace = TestWorkspace::new("docs");
    let configured = workspace.path().join("configured");
    let authorized = workspace.path().join("authorized");
    fs::create_dir_all(&configured).expect("configured dir");
    fs::create_dir_all(&authorized).expect("authorized dir");
    fs::write(configured.join("decoy.ptz"), b"12345").expect("decoy document");
    fs::write(authorized.join("listed.ptz"), b"1234567890").expect("listed document");
    fs::write(authorized.join("notes.txt"), b"ignored").expect("non document");

    let dir = Dir::open_ambient_dir(&authorized, cap_std::ambient_authority())
        .expect("authorized handle");
    // The configured path and the handle deliberately differ. Only the
    // handle's entries may appear, which proves the path is not reopened.
    let value = documents_resource(
        std::slice::from_ref(&configured),
        std::slice::from_ref(&dir),
    );
    drop(dir);
    let documents = value["documents"].as_array().expect("documents");
    assert_eq!(documents.len(), 1, "only the handle's .ptz is listed");
    let expected = configured.join("listed.ptz").to_string_lossy().into_owned();
    assert_eq!(documents[0]["path"], expected.as_str());
    assert_eq!(documents[0]["bytes"], 10);
}

/// RED: the inventory compared `.ptz` case-sensitively, so a valid
/// `art.PTZ` was omitted, and it listed a directory named `archive.ptz`
/// even though reads reject nonregular entries. GREEN: the extension match
/// ignores case and only regular files are listed.
#[test]
fn documents_resource_lists_regular_ptz_case_insensitively() {
    let workspace = TestWorkspace::new("docs-case");
    let root = workspace.path().join("root");
    fs::create_dir_all(root.join("archive.ptz")).expect("directory with the extension");
    fs::write(root.join("art.PTZ"), b"1234").expect("uppercase document");
    fs::write(root.join("plain.ptz"), b"123456").expect("lowercase document");

    let dir =
        Dir::open_ambient_dir(&root, cap_std::ambient_authority()).expect("authorized handle");
    let value = documents_resource(std::slice::from_ref(&root), std::slice::from_ref(&dir));
    drop(dir);

    let names: Vec<_> = value["documents"]
        .as_array()
        .expect("documents")
        .iter()
        .map(|document| document["path"].as_str().expect("path").to_owned())
        .collect();
    assert_eq!(
        names.len(),
        2,
        "the directory and non-PTZ files are skipped"
    );
    assert!(names.iter().any(|name| name.ends_with("art.PTZ")));
    assert!(names.iter().any(|name| name.ends_with("plain.ptz")));
}

/// RED: a supplied non-string value was read as absent, so a malformed
/// payload silently applied the operation default. GREEN: only an absent
/// key defaults; a non-string value is rejected.
#[test]
fn optional_text_field_rejects_a_non_string_value() {
    let mut fields = Map::new();
    assert_eq!(
        f_opt_str(&fields, "align").expect("absent key defaults"),
        None
    );
    fields.insert("align".to_owned(), json!("center"));
    assert_eq!(
        f_opt_str(&fields, "align").expect("string value"),
        Some("center".to_owned())
    );
    fields.insert("align".to_owned(), json!(4));
    assert!(
        f_opt_str(&fields, "align").is_err(),
        "a non-string value must not fall back to the default"
    );
}

/// RED: plain output only read a top-level `changed` field, so a
/// destructive result printed `changed=false` and hid the recovery id.
/// GREEN: the effect name and `entry_id` from the nested result are shown.
#[test]
fn plain_output_reports_the_destructive_effect_and_recovery_id() {
    let value = json!({
        "ok": true,
        "operation": "delete-file",
        "result": {"deleted": true, "committed": true, "entry_id": "entry-1"},
    });
    let effect = destructive_effect(&value).expect("destructive effect");
    assert_eq!(effect.name, "deleted");
    assert_eq!(effect.recovery_id, Some("entry-1"));
    assert!(
        destructive_effect(&json!({"ok": true, "result": {"changed": true}})).is_none(),
        "a non-destructive result has no effect"
    );
}

/// RED: the handshake read a pathname outside the configured read root.
/// GREEN: the root-bound reader refuses it before any bytes are returned.
#[test]
fn handshake_outside_the_read_root_is_refused() {
    let workspace = TestWorkspace::new("handshake-root");
    let root = workspace.path().join("root");
    fs::create_dir_all(&root).expect("read root");
    let root = fs::canonicalize(&root).expect("canonical read root");
    let inside = root.join("handshake.json");
    fs::write(&inside, br#"{"port":1}"#).expect("inside handshake");
    let outside = workspace.path().join("outside.json");
    fs::write(&outside, br#"{"port":2}"#).expect("outside handshake");
    let files = RootFileIo::new(std::slice::from_ref(&root), &[]).expect("valid roots");

    assert_eq!(
        read_handshake_under_root(&files, &inside).expect("inside handshake"),
        r#"{"port":1}"#
    );
    assert!(
        read_handshake_under_root(&files, &outside).is_err(),
        "a handshake outside the read root must be refused"
    );
}

/// RED: the handshake was opened by pathname before the size bound, so a
/// FIFO substituted for it blocked the MCP request. GREEN: the root-bound
/// reader opens non-blocking and refuses the non-regular entry at once.
#[cfg(unix)]
#[test]
fn handshake_pipe_is_refused_without_blocking() {
    let workspace = TestWorkspace::new("handshake-pipe");
    let root = workspace.path().join("root");
    fs::create_dir_all(&root).expect("read root");
    let root = fs::canonicalize(&root).expect("canonical read root");
    let pipe = root.join("handshake");
    let status = std::process::Command::new("mkfifo")
        .arg(&pipe)
        .status()
        .expect("mkfifo is available");
    assert!(status.success(), "pipe was created");
    let files = RootFileIo::new(std::slice::from_ref(&root), &[]).expect("valid roots");

    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = sender.send(read_handshake_under_root(&files, &pipe).is_err());
    });
    let outcome = receiver.recv_timeout(std::time::Duration::from_secs(2));
    assert!(
        outcome.is_ok(),
        "the handshake read did not block on the pipe"
    );
    assert!(outcome.expect("read returned"), "the pipe is refused");
}

/// RED: live_call trusted the configured pathname, so a directory replaced
/// after startup could serve another handshake. GREEN: the read is refused
/// when a configured root no longer names the startup directory.
#[cfg(unix)]
#[test]
fn a_replaced_read_root_is_refused() {
    use photrez_storage::file_io::root_still_names;

    let workspace = TestWorkspace::new("live-root-swap");
    let root = workspace.path().join("root");
    fs::create_dir_all(&root).expect("read root");
    let startup =
        Dir::open_ambient_dir(&root, cap_std::ambient_authority()).expect("startup handle");
    assert!(root_still_names(&root, &startup));

    let moved = workspace.path().join("moved");
    fs::rename(&root, &moved).expect("root moves");
    fs::create_dir_all(&root).expect("replacement root");

    assert!(
        !root_still_names(&root, &startup),
        "a repointed root is refused"
    );
}

/// RED: the live subcommand had no `delete-cropped-pixels` flag, so a CLI
/// crop always discarded outside pixels. GREEN: an explicit `false`
/// reaches the bridge params and an omitted flag stays absent.
#[test]
fn live_crop_flag_reaches_the_bridge_params() {
    let args: Vec<String> = [
        "photrez-agent",
        "live",
        "--handshake",
        "handshake.json",
        "--method",
        "apply-crop",
        "--delete-cropped-pixels",
        "false",
    ]
    .iter()
    .map(|arg| (*arg).to_owned())
    .collect();
    let parsed = parse_args(&args).expect("valid live args");
    let live = parsed.live.expect("live params");
    assert_eq!(live.params["delete_cropped_pixels"], json!(false));

    let omitted: Vec<String> = [
        "photrez-agent",
        "live",
        "--handshake",
        "handshake.json",
        "--method",
        "apply-crop",
    ]
    .iter()
    .map(|arg| (*arg).to_owned())
    .collect();
    let parsed = parse_args(&omitted).expect("valid live args");
    let live = parsed.live.expect("live params");
    assert!(
        live.params.get("delete_cropped_pixels").is_none(),
        "an omitted flag must keep the bridge default"
    );
}
