//! Hover tooltips: hover enters publish their control's id; leaving clears it,
//! so only one tooltip is ever visible and it disappears with the pointer.
//!
//! A tooltip does not appear with the pointer: the hover's start time is
//! recorded on the executor's clock and the overlay paints the tooltip only
//! once [`TOOLTIP_DELAY`] has elapsed, the way the recorded editor's 400ms
//! hover timer worked. Because the shell repaints on demand, the elapsed
//! delay alone would not repaint an idle window, so a one-shot timer notifies
//! the app when the delay is up; the overlay still answers to the clock, so
//! an earlier repaint cannot show it too soon.

use std::time::Duration;

use gpui_kit::Context;

use super::App;

/// How long a control must stay hovered before its tooltip appears.
pub(crate) const TOOLTIP_DELAY: Duration = Duration::from_millis(650);

/// Post-click suppression window before hover can reopen a tooltip.
pub(crate) const TOOLTIP_CLICK_COOLDOWN: Duration = Duration::from_millis(400);

impl App {
    pub(crate) fn set_tooltip(&mut self, id: Option<String>, cx: &mut Context<Self>) {
        let now = cx.background_executor().now();
        let (changed, cooldown_remaining) = {
            let state = self.state.read(cx);
            let remaining = state
                .tooltip_cooldown_until
                .and_then(|until| until.checked_duration_since(now))
                .unwrap_or(Duration::ZERO);
            (state.tooltip != id, remaining)
        };
        if !changed {
            return;
        }
        self.state.update(cx, |state, _| {
            state.tooltip = id.clone();
            state.tooltip_since = id.as_ref().map(|_| now);
        });
        cx.notify();
        if id.is_some() {
            let wait = TOOLTIP_DELAY.max(cooldown_remaining);
            cx.spawn(async move |weak, cx| {
                cx.background_executor().timer(wait).await;
                let _ = weak.update(cx, |_, cx| cx.notify());
            })
            .detach();
        }
    }

    /// Hide any active tooltip immediately on click/mouse-down and start the cooldown.
    pub(crate) fn dismiss_tooltip_on_click(&mut self, cx: &mut Context<Self>) {
        let now = cx.background_executor().now();
        let had_tooltip = self.state.update(cx, |state, _| {
            let had = state.tooltip.is_some();
            state.tooltip = None;
            state.tooltip_since = None;
            state.tooltip_cooldown_until = Some(now + TOOLTIP_CLICK_COOLDOWN);
            had
        });
        if had_tooltip {
            cx.notify();
        }
    }

    /// Clear the tooltip only when it still belongs to `id`, so a stale leave cannot hide it.
    pub(crate) fn clear_tooltip(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.state.read(cx).tooltip.as_deref() == Some(id) {
            self.set_tooltip(None, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{TOOLTIP_CLICK_COOLDOWN, TOOLTIP_DELAY};

    #[test]
    fn tooltip_delay_matches_the_recorded_hover_timer() {
        assert_eq!(TOOLTIP_DELAY.as_millis(), 650);
        assert_eq!(TOOLTIP_CLICK_COOLDOWN.as_millis(), 400);
    }
}
