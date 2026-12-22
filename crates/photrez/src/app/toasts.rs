//! The live toast queue: a module-level queue the views read at render time.
//!
//! `show_toast` refreshes an identical active `{ message, severity }` row in
//! place, appends otherwise, evicts the oldest entry once the stack exceeds
//! three, and arms a timer that dismisses that exact id. The queue is projected
//! into `AppState` so the renderer stays a pure function of state; this module
//! owns only the queue arithmetic and the timers.
//!
//! Dismiss timers are fixed per level: 3500 ms for info and warn, 5000 ms
//! for error.

use std::time::Duration;

use gpui_kit::Context;

use crate::state::{Toast, ToastSeverity};

use super::App;

/// The dismissal delay for the info and warn levels.
const SHORT_DISMISS: Duration = Duration::from_millis(3_500);

/// The dismissal delay for the error level.
const ERROR_DISMISS: Duration = Duration::from_millis(5_000);

/// Three rows is the visible cap, so a fourth push drops the oldest.
const MAX_TOASTS: usize = 3;

/// Append, or re-identify an identical active row so its old timer goes stale.
fn upsert_toast(toasts: &mut Vec<Toast>, id: u64, message: String, severity: ToastSeverity) {
    if let Some(existing) = toasts
        .iter_mut()
        .find(|toast| toast.message == message && toast.severity == severity)
    {
        existing.id = id;
        return;
    }
    toasts.push(Toast {
        id,
        message,
        severity,
    });
    let overflow = toasts.len().saturating_sub(MAX_TOASTS);
    toasts.drain(..overflow);
}

impl App {
    /// Push a toast and arm its dismissal timer.
    pub(crate) fn show_toast(
        &mut self,
        message: impl Into<String>,
        severity: ToastSeverity,
        cx: &mut Context<Self>,
    ) {
        let id = self.state.read(cx).next_toast_id;
        let message = message.into();
        self.state.update(cx, |state, _| {
            state.next_toast_id = state.next_toast_id.saturating_add(1);
            upsert_toast(&mut state.toasts, id, message, severity);
        });
        cx.notify();
        let duration = match severity {
            ToastSeverity::Error => ERROR_DISMISS,
            ToastSeverity::Info | ToastSeverity::Warn => SHORT_DISMISS,
        };
        cx.spawn(async move |weak, cx| {
            cx.background_executor().timer(duration).await;
            let _ = weak.update(cx, |app, cx| app.dismiss_toast(id, cx));
        })
        .detach();
    }

    /// Push a warning unless the same message is already on screen.
    pub(crate) fn show_warning_once(&mut self, message: impl Into<String>, cx: &mut Context<Self>) {
        let message = message.into();
        if self
            .state
            .read(cx)
            .toasts
            .iter()
            .any(|toast| toast.message == message)
        {
            return;
        }
        self.show_toast(message, ToastSeverity::Warn, cx);
    }

    /// A refused user action: a toast, not the persistent save/recovery line.
    pub(crate) fn show_action_error(&mut self, message: impl Into<String>, cx: &mut Context<Self>) {
        self.show_toast(message, ToastSeverity::Warn, cx);
    }

    /// Drop the toast with `id`; a no-op when it was already evicted.
    pub(crate) fn dismiss_toast(&mut self, id: u64, cx: &mut Context<Self>) {
        let changed = {
            let state = self.state.read(cx);
            state.toasts.iter().any(|toast| toast.id == id)
        };
        if changed {
            self.state
                .update(cx, |state, _| state.toasts.retain(|toast| toast.id != id));
            cx.notify();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{ERROR_DISMISS, MAX_TOASTS, SHORT_DISMISS, upsert_toast};
    use crate::state::{Toast, ToastSeverity};

    #[test]
    fn durations_match_the_source() {
        assert_eq!(SHORT_DISMISS.as_millis(), 3_500);
        assert_eq!(ERROR_DISMISS.as_millis(), 5_000);
        assert_eq!(MAX_TOASTS, 3);
    }

    #[test]
    fn an_identical_toast_refreshes_in_place_instead_of_stacking() {
        let mut toasts = Vec::new();
        upsert_toast(&mut toasts, 1, "Brush: refused".into(), ToastSeverity::Warn);
        upsert_toast(&mut toasts, 2, "Brush: refused".into(), ToastSeverity::Warn);
        assert_eq!(toasts.len(), 1, "the duplicate row does not stack");
        assert_eq!(toasts[0].id, 2, "the row carries the refreshed id");
    }

    #[test]
    fn a_different_severity_is_a_different_toast() {
        let mut toasts = Vec::new();
        upsert_toast(&mut toasts, 1, "Save failed".into(), ToastSeverity::Warn);
        upsert_toast(&mut toasts, 2, "Save failed".into(), ToastSeverity::Error);
        assert_eq!(toasts.len(), 2);
    }

    #[test]
    fn the_stack_keeps_the_newest_three() {
        let mut toasts: Vec<Toast> = Vec::new();
        for id in 0..5 {
            upsert_toast(
                &mut toasts,
                id,
                format!("message {id}"),
                ToastSeverity::Info,
            );
        }
        assert_eq!(toasts.len(), MAX_TOASTS);
        assert_eq!(toasts[0].id, 2);
        assert_eq!(toasts[2].id, 4);
    }
}
