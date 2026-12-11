use super::MAX_REQUEST_BYTES;
use super::error::*;
use super::handshake::*;
use super::session::*;
use super::state::*;
use super::transport::*;
use crate::app::App as PhotrezApp;

const DISPATCH: &str = include_str!("dispatch.rs");
const STATE: &str = include_str!("state.rs");
const TRANSPORT: &str = include_str!("transport.rs");
const ERROR_SOURCE: &str = include_str!("error.rs");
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
        super::handshake::handshake_acl::only_current_user_has_access(&path),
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
    let dispatch = DISPATCH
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
    let response = super::error::error("no_document", "No document is open");
    assert_eq!(response["error"]["code"], "no_document");
    assert_eq!(
        response["error"]["next_action"],
        "Open a document and retry."
    );

    let active_core = STATE
        .split("fn active_core(")
        .nth(1)
        .expect("active_core body")
        .split("\n    fn ")
        .next()
        .expect("active_core only");
    assert!(active_core.contains("error(\"no_document\", \"No document is open\")"));
    assert!(active_core.contains("error(\"session_unknown\", \"The active session is missing\")"));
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
    let source = STATE;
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
    let source = TRANSPORT;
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
    assert!(ERROR_SOURCE.contains("\"request_timeout\" =>"));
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
    let source = DISPATCH;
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
    let source = DISPATCH;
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
    let snapshot = STATE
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
        let rejected = live_crop_options(&payload).expect_err("a bad live crop option must fail");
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
    let params = json!({"document_id": "doc-a", "session_generation": 1, "expected_version": 5});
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
    let params = json!({"document_id": "doc-a", "session_generation": 1, "expected_version": 6});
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
    let params = json!({"document_id": "doc-a", "session_generation": 2, "expected_version": 2});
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
    let source = DISPATCH;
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
    let source = DISPATCH;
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
    let source = DISPATCH;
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
    let source = DISPATCH;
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
        before.find("\"session_generation\"").unwrap() > before.find("\"render_bytes\"").unwrap()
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
    let source = DISPATCH;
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
    let source = DISPATCH;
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
    let source = DISPATCH;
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
    let source = DISPATCH;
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
