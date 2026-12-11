use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::thread;
use std::time::Instant;

use gpui_kit::{App as AppContext, Context, Entity, WeakEntity};
use serde_json::{Value, json};

use crate::app::App as PhotrezApp;

use super::error::error;
use super::handshake::{bridge_token, write_handshake};
use super::transport::serve;
use super::{CONSENT_LIFETIME, POLL_INTERVAL};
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
pub(super) struct HandshakeFile {
    pub(super) path: PathBuf,
    pub(super) written: String,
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
    pub(super) handshake: Option<HandshakeFile>,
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
/// A grant that existed but passed its deadline is different from no grant:
/// the shell offers renewal only in the first case.
pub(super) fn consent_expired(bridge: &Bridge) -> bool {
    bridge.consent != BridgeConsent::None
        && bridge.consent_expires.is_none_or(|at| Instant::now() >= at)
}

/// The deadline of the current, still-live grant. No grant, no consent, or an
/// already passed deadline yields nothing, so no redraw is armed for it.
pub(super) fn consent_redraw_deadline(bridge: Option<&Bridge>) -> Option<(u64, Instant)> {
    let bridge = bridge?;
    let deadline = (bridge.consent != BridgeConsent::None)
        .then_some(bridge.consent_expires)
        .flatten()
        .filter(|at| Instant::now() < *at)?;
    Some((bridge.consent_generation, deadline))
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

    pub(super) fn authorize(&self, request: &BridgeRequest, write: bool) -> Result<(), Value> {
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
    pub(super) fn ui_history_availability(
        history_enabled: bool,
        text_edit_open: bool,
        cursor: Option<(u64, usize)>,
    ) -> (bool, bool) {
        if !history_enabled || text_edit_open {
            return (false, false);
        }
        Self::core_history_availability(cursor)
    }

    pub(super) fn text_edit_layer_matches(open_layer_id: Option<&str>, layer_id: &str) -> bool {
        open_layer_id == Some(layer_id)
    }

    /// Undo and redo stay unavailable while an inline text edit is open: the
    /// edit owns the visible state, and a history step would move it underneath.
    pub(super) fn history_text_edit_error(text_edit_open: bool) -> Option<Value> {
        text_edit_open.then(|| {
            error(
                "text_edit_open",
                "undo and redo are unavailable while a text edit is open",
            )
        })
    }

    pub(super) fn core_history_availability(cursor: Option<(u64, usize)>) -> (bool, bool) {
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
    pub(super) fn core_history_can_step(cursor: Option<(u64, usize)>, undo: bool) -> bool {
        let (can_undo, can_redo) = Self::core_history_availability(cursor);
        if undo { can_undo } else { can_redo }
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
