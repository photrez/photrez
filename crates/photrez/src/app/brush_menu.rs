//! The brush/eraser right-click menu.
//!
//! The menu only answers while the brush or eraser is active; this module
//! routes the same right-click through the canvas pointer path and stores the
//! anchor in `AppState::brush_menu`. The panel reads and writes the same
//! brush/eraser settings the option bar owns; nothing here belongs in core.

use gpui_kit::Context;

use crate::state::ToolId;

use super::App;

/// Maps a paint size in pixels to the menu's 0..100 slider position.
pub(crate) fn paint_size_to_slider(size: f64) -> f64 {
    let clamped = size.clamp(1.0, 2000.0);
    if clamped <= 500.0 {
        return ((clamped - 1.0) / 499.0 * 75.0).round();
    }
    let t = ((clamped - 500.0) / 1500.0).sqrt();
    (75.0 + t * 25.0).round()
}

/// Inverse of [`paint_size_to_slider`]: slider position back to pixels.
pub(crate) fn slider_to_paint_size(slider: f64) -> f64 {
    let clamped = slider.clamp(0.0, 100.0);
    if clamped <= 75.0 {
        return (1.0 + 499.0 * (clamped / 75.0)).round();
    }
    let t = (clamped - 75.0) / 25.0;
    (500.0 + 1500.0 * t * t).round()
}

impl App {
    /// The anchor is the pointer; the view clamps it to
    /// the window, leaving 220 px of width and 260 px of height clear.
    pub(crate) fn open_brush_menu(&mut self, x: f32, y: f32, cx: &mut Context<Self>) {
        self.state.update(cx, |state, _| {
            state.context_menu = None;
            state.brush_menu = Some((x, y));
        });
        cx.notify();
    }

    pub(crate) fn close_brush_menu(&mut self, cx: &mut Context<Self>) {
        if self.state.read(cx).brush_menu.is_none() {
            return;
        }
        self.commit_brush_menu_edit(cx);
        self.state.update(cx, |state, _| state.brush_menu = None);
        cx.notify();
    }

    /// A live inline edit on a menu slider ends with the menu.
    fn commit_brush_menu_edit(&mut self, cx: &mut Context<Self>) {
        let is_brush_field = self.state.read(cx).num_field.as_ref().is_some_and(|field| {
            matches!(
                field.id,
                "opt-brush-size" | "opt-brush-hardness" | "opt-brush-opacity"
            )
        });
        if is_brush_field {
            self.commit_num_field(cx);
        }
    }

    /// The menu writes the active tool's settings and clears the preset id,
    /// the same way the size, hardness and opacity controls do.
    pub(crate) fn brush_menu_set_from_fraction(
        &mut self,
        slot: crate::state::SliderTarget,
        fraction: f64,
        cx: &mut Context<Self>,
    ) {
        let fraction = fraction.clamp(0.0, 1.0);
        self.state.update(cx, |state, _| {
            let eraser = state.active_tool == ToolId::Eraser;
            if eraser {
                state.eraser_preset_index = usize::MAX;
            } else {
                state.brush_preset_index = usize::MAX;
            }
            match slot {
                crate::state::SliderTarget::BrushMenuSize
                | crate::state::SliderTarget::BrushBarSize => {
                    let size = slider_to_paint_size(fraction * 100.0);
                    if eraser {
                        state.eraser.size = size;
                    } else {
                        state.brush.size = size;
                    }
                }
                crate::state::SliderTarget::BrushMenuHardness => {
                    if eraser {
                        state.eraser.hardness = fraction;
                    } else {
                        state.brush.hardness = fraction;
                    }
                }
                crate::state::SliderTarget::BrushMenuStrength => {
                    if eraser {
                        state.eraser.opacity = fraction;
                    } else {
                        state.brush.opacity = fraction;
                    }
                }
                _ => {}
            }
        });
        cx.notify();
    }

    /// Applying a preset writes all five values, records its id and closes
    /// the panel.
    pub(crate) fn brush_menu_apply_preset(&mut self, index: usize, cx: &mut Context<Self>) {
        let eraser = self.state.read(cx).active_tool == ToolId::Eraser;
        let Some(&(_, _, _, _, _, eraser_only)) = super::tool_settings::BRUSH_PRESETS.get(index)
        else {
            return;
        };
        if eraser_only && !eraser {
            return;
        }
        self.commit_brush_menu_edit(cx);
        self.apply_brush_preset(index, cx);
        self.state.update(cx, |state, _| state.brush_menu = None);
        cx.notify();
    }

    /// Reset: tool defaults with flow 1, smoothing 0 and no
    /// preset, then close.
    pub(crate) fn brush_menu_reset(&mut self, cx: &mut Context<Self>) {
        self.commit_brush_menu_edit(cx);
        self.state.update(cx, |state, _| {
            if state.active_tool == ToolId::Eraser {
                state.eraser_preset_index = usize::MAX;
            } else {
                state.brush_preset_index = usize::MAX;
            }
            if state.active_tool == ToolId::Eraser {
                state.eraser.size = 32.0;
                state.eraser.hardness = 1.0;
                state.eraser.opacity = 1.0;
                state.eraser.flow = 1.0;
                state.eraser.smoothing = 0.0;
            } else {
                state.brush.size = 20.0;
                state.brush.hardness = 0.8;
                state.brush.opacity = 1.0;
                state.brush.flow = 1.0;
                state.brush.smoothing = 0.0;
            }
            state.brush_menu = None;
        });
        cx.notify();
    }

    #[cfg(test)]
    pub(crate) fn brush_menu_for_test(&self, cx: &gpui_kit::App) -> Option<(f32, f32)> {
        self.state.read(cx).brush_menu
    }
}
