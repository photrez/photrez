//! The bottom-right toast stack: a window-filling layer pinned 24px from the
//! right and bottom edges, with an 8px column gap. Append the host late in the
//! tree; GPUI has no stacking index.

use gpui_kit::base::v_flex;
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, BoxShadow, Div, Hsla, TestSupportExt, div, px};

use crate::components::ui;
use crate::state::AppState;
use crate::tokens::color;

/// Toast insets relative to the canvas: 16px clear of the dock and status bar.
pub fn canvas_insets(
    dock_open: bool,
    chrome_visible: bool,
    dock_w: f32,
    statusbar_h: f32,
) -> (f32, f32) {
    (
        (if dock_open && chrome_visible {
            dock_w
        } else {
            0.0
        }) + 16.0,
        (if chrome_visible { statusbar_h } else { 0.0 }) + 16.0,
    )
}

/// One toast's border-box height: 1 + 8 + 18.75 + 8 + 1 = 36.75. The manifest
/// displays 37; the fractional value comes from the 18.75px line box, not rounding.
// reason: used by tests only, so allow rather than expect.
#[allow(dead_code)]
pub const TOAST_H: f32 = 36.75;

/// Gap between stacked toasts: 3 x 36.75 + 2 x 8 = 126.25, the recorded stack height.
pub const TOAST_GAP: f32 = 8.0;

/// 1rem horizontal padding: the first ink column sits ~17px from the box edge
/// (1px border + 16px).
const PAD_X: f32 = 16.0;

const PAD_Y: f32 = 8.0;

const RADIUS: f32 = 4.0;

const TEXT_SIZE: f32 = 12.5;

/// Line box for the toast text: 12.5 x 1.5. GPUI's default is not 18.75, and the
/// 36.75 box height hangs on it, so it must be exact rather than stylistic.
const LINE_H: f32 = 18.75;

/// Black at 10%: the alpha of both large-shadow layers, read from the recorded
/// pixels. No token names it yet; consolidate next to `BLACK_40` if a second
/// component needs a shadow.
const SHADOW_10: Hsla = Hsla {
    h: 0.0,
    s: 0.0,
    l: 0.0,
    a: 0.1,
};

/// The production host: the live queue from [`AppState::toasts`] in the
/// bottom-right stack. Rows carry their queue id as element id for mounted
/// tests; the recorded status and alert roles have no GPUI surface yet.
pub fn render_live(
    state: &gpui_kit::Entity<AppState>,
    right_inset: f32,
    bottom_inset: f32,
    cx: &Context<crate::app::App>,
) -> Div {
    let toasts = state.read(cx).toasts.clone();
    let stack: Vec<AnyElement> = toasts
        .into_iter()
        .map(|toast| {
            render_toast(&toast.message, toast.severity)
                .id(format!("toast-{}", toast.id))
                .test_support()
                .into_any_element()
        })
        .collect();
    host(stack, right_inset, bottom_inset)
}

fn host(stack: Vec<AnyElement>, right_inset: f32, bottom_inset: f32) -> Div {
    // A window-filling layer: .inset(px(0.)) is the fill pattern ui::slider uses,
    // and flex alignment avoids .right()/.bottom() so the stack hugs its width.
    div()
        .absolute()
        .inset(px(0.))
        .flex()
        .justify_end()
        .items_end()
        .pr(px(right_inset))
        .pb(px(bottom_inset))
        // v_flex() defaults to items_center(); stretch so every toast shares the
        // container width (78.281px recorded).
        .child(v_flex().items_stretch().gap(px(TOAST_GAP)).children(stack))
}

/// One toast: severity-accented border, 16px/8px padding, 12.5px text, large shadow.
fn render_toast(message: &str, severity: crate::state::ToastSeverity) -> Div {
    use crate::state::ToastSeverity;
    let accent = match severity {
        ToastSeverity::Info => color::TEXT_DIM,
        ToastSeverity::Warn => color::AMBER_400,
        ToastSeverity::Error => color::ROSE_400,
    };
    div()
        // The widest child sits at exactly its max-content width, so nowrap
        // prevents fractional rounding from tipping it into a second line.
        .whitespace_nowrap()
        .rounded(px(RADIUS))
        .border_1()
        .border_color(accent)
        .bg(color::PANEL)
        .px(px(PAD_X))
        .py(px(PAD_Y))
        .font_family(ui::FONT_UI)
        .text_size(px(TEXT_SIZE))
        .line_height(px(LINE_H))
        .text_color(color::TEXT)
        // Both layers show: the 8px gaps sit inside the element and reveal the
        // shadow on the dock.
        .shadow(shadow_lg())
        .child(
            gpui_kit::base::h_flex()
                .items_center()
                .gap(px(8.0))
                .child(
                    div()
                        .size(px(6.0))
                        .rounded_full()
                        .flex_shrink_0()
                        .bg(accent),
                )
                .child(message.to_string()),
        )
}

/// The theme's large shadow as GPUI layers, both at 10% black. Measured at gap 2:
/// a `#333333` rule under a toast reads `#2E2E2E`.
fn shadow_lg() -> Vec<BoxShadow> {
    vec![
        BoxShadow::new(px(0.), px(10.), SHADOW_10)
            .blur_radius(px(15.))
            .spread_radius(px(-3.)),
        BoxShadow::new(px(0.), px(4.), SHADOW_10)
            .blur_radius(px(6.))
            .spread_radius(px(-4.)),
    ]
}

#[cfg(test)]
mod tests;
