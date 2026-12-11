//! Opt-in loopback bridge for live editor control.
//!
//! The bridge never writes files and never owns document state. Requests are
//! executed against the open session's core registry on the UI thread, through
//! the same authority the application uses. No listener exists unless a live
//! session is explicitly started.

mod dispatch;
mod error;
mod handshake;
mod session;
mod state;
#[cfg(test)]
mod tests;
mod transport;

use std::time::Duration;

pub(crate) use session::{Bridge, BridgeConsent, start};

pub(super) const CONSENT_LIFETIME: Duration = Duration::from_secs(30 * 60);
pub(super) const REQUEST_TIMEOUT: Duration = Duration::from_secs(2);
// The editor answers on its UI thread. A stalled frame must not pin the single
// listener slot, so the reply wait is bounded like the request read.
pub(super) const REPLY_TIMEOUT: Duration = Duration::from_secs(30);
// A UI snapshot can serialize a large accessibility tree. A short write
// timeout truncates that response on slower machines, so keep a separate,
// generous ceiling for replies.
pub(super) const RESPONSE_TIMEOUT: Duration = Duration::from_secs(30);
pub(super) const POLL_INTERVAL: Duration = Duration::from_millis(25);
// Bound a request line so a client that never sends a newline cannot grow the
// buffer without limit. The deadline below starts with the connection and does
// not move as bytes arrive.
pub(super) const MAX_REQUEST_BYTES: usize = 64 * 1024;
// Short reads let the loop observe the deadline and cancellation promptly.
pub(super) const READ_SLICE: Duration = Duration::from_millis(50);
