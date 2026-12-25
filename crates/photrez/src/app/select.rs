//! Option-bar dropdowns: one open at a time; choosing an option applies it and
//! closes the panel. Escape closes without changing the value.

use gpui_kit::{Context, Window};
use photrez_core::document::layer_params::{ShapeFill, ShapeFillKind, ShapeKind};

use super::App;

/// Which floating panels were open when the current press began.
#[derive(Clone, Copy, Default)]
pub(crate) struct OpenPanelsAtPress {
    select: Option<&'static str>,
    more: bool,
    stroke: bool,
    fill: bool,
    text_stroke: bool,
    crop_ratio: bool,
    crop_unit: bool,
    color_picker: bool,
    rename: bool,
    layers_opacity: bool,
}

impl OpenPanelsAtPress {
    fn read(state: &crate::state::AppState) -> Self {
        Self {
            select: state.open_select,
            more: state.more_open,
            stroke: state.stroke_popover_open,
            fill: state.fill_popover_open,
            text_stroke: state.text_stroke_popover_open,
            crop_ratio: state.crop.ratio_open,
            crop_unit: state.crop.unit_open,
            color_picker: state.color_picker.is_some(),
            rename: state.rename_layer.is_some(),
            layers_opacity: state.layers_opacity_open,
        }
    }

    /// Whether the Color Picker was open when this press began.
    pub(crate) fn picker_was_open(&self) -> bool {
        self.color_picker
    }

    /// Whether an inline layer rename was open when this press began.
    pub(crate) fn rename_was_open(&self) -> bool {
        self.rename
    }
}

/// A Line renders its stroke, never a gradient. Only a gradient fill needs the
/// Solid fallback, so an unfilled shape stays unfilled.
fn line_fill_fallback(fill: &mut ShapeFill) {
    if fill.kind == ShapeFillKind::Gradient {
        // `fill.color` mirrors the first gradient stop. A reversed
        // foreground-to-transparent gradient stores a zero-alpha first
        // stop there, which would stroke invisibly; fall back to the
        // opaque second stop. Reversed opaque gradients keep their
        // first stop, as before.
        if color_is_transparent(&fill.color)
            && let Some(other) = fill
                .gradient
                .as_ref()
                .and_then(|gradient| gradient.stops.get(1))
                .filter(|stop| !color_is_transparent(&stop.color))
        {
            fill.color = other.color.clone();
        }
        fill.kind = ShapeFillKind::Solid;
        fill.gradient = None;
    }
}

/// True for an `#RRGGBBAA` or `#RGBA` hex color whose alpha is zero.
fn color_is_transparent(hex: &str) -> bool {
    let digits = hex.strip_prefix('#').unwrap_or(hex);
    if !digits.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return false;
    }
    let alpha = match digits.len() {
        4 => &digits[3..],
        8 => &digits[6..],
        _ => return false,
    };
    alpha.bytes().all(|byte| byte == b'0')
}

impl App {
    pub(crate) fn toggle_select(
        &mut self,
        id: &'static str,
        active: usize,
        count: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let open = self.state.read(cx).open_select == Some(id);
        self.state.update(cx, |state, _| {
            if open {
                state.open_select = None;
            } else {
                state.open_select = Some(id);
                // No current value (the brush default is `usize::MAX`) opens
                // on the first row, as an unset selection does.
                state.select_cursor = if active < count { active } else { 0 };
                state.select_count = count;
                state.font_search.clear();
                state.font_favorites_only = false;
                // The brush preset and crop guide lists live inside the overflow panel.
                if !matches!(
                    id,
                    "opt-brush-preset" | "crop-guide" | "opt-gradient-preset" | "opt-box-mode"
                ) {
                    state.more_open = false;
                }
            }
        });
        // Any select change ends a font preview, whichever trigger was pressed.
        self.reset_font_preview(cx);
        if !open && crate::app::font_picker::is_font_picker(id) {
            let family = {
                let state = self.state.read(cx);
                state
                    .selected_text_font_family
                    .clone()
                    .unwrap_or_else(|| state.text_font_family.clone())
            };
            let rows = self.current_font_rows(cx);
            let index = crate::app::font_picker::font_family_index(&rows, &family);
            self.state.update(cx, |state, _| state.font_cursor = index);
        }
        if !open {
            // Escape is bound in the Canvas context; keep that context active
            // while the dropdown is open so it closes without changing focus
            // behaviour elsewhere.
            window.focus(&self.canvas_focus_handle, cx);
        }
        cx.notify();
    }

    /// Escape closes the Layers opacity popover from any focused descendant.
    pub(crate) fn workspace_escape_popovers(
        &mut self,
        event: &gpui_kit::KeyDownEvent,
        cx: &mut Context<Self>,
    ) {
        if event.keystroke.key != "escape" || !self.state.read(cx).layers_opacity_open {
            return;
        }
        self.finish_slider_drag_if_any(cx);
        self.state
            .update(cx, |state, _| state.layers_opacity_open = false);
        cx.notify();
    }

    /// The Layers header's opacity popover, exclusive with other floating panels.
    pub(crate) fn toggle_layers_opacity(
        &mut self,
        window: &mut gpui_kit::Window,
        cx: &mut Context<Self>,
    ) {
        let open = self.state.read(cx).layers_opacity_open;
        self.commit_num_field(cx);
        if open {
            self.finish_slider_drag_if_any(cx);
        }
        self.state.update(cx, |state, _| {
            state.layers_opacity_open = !open;
            if state.layers_opacity_open {
                state.open_select = None;
                state.more_open = false;
            }
        });
        // Focus the track so Escape and the arrow keys work without a second click.
        if !open
            && let Some(handle) = self
                .state
                .read(cx)
                .slider_focus_for(crate::state::SliderTarget::LayersHeaderOpacity)
        {
            window.focus(&handle, cx);
        }
        cx.notify();
    }

    /// The dialog-field variant: same toggle without the canvas focus handoff,
    /// which would pull focus out of the dialog's own trap.
    pub(crate) fn toggle_select_stay(
        &mut self,
        id: &'static str,
        active: usize,
        count: usize,
        cx: &mut Context<Self>,
    ) {
        let open = self.state.read(cx).open_select == Some(id);
        self.state.update(cx, |state, _| {
            state.open_select = if open { None } else { Some(id) };
            state.select_cursor = if active < count { active } else { 0 };
            state.select_count = count;
        });
        cx.notify();
    }

    /// Moves the open dropdown's highlight; Enter commits it.
    pub(crate) fn select_arrow(&mut self, delta: isize, cx: &mut Context<Self>) {
        let Some(id) = self.state.read(cx).open_select else {
            return;
        };
        if crate::app::font_picker::is_font_picker(id) {
            self.move_font_cursor(delta, cx);
            return;
        }
        let (count, cursor) = {
            let state = self.state.read(cx);
            (state.select_count, state.select_cursor)
        };
        if count == 0 {
            return;
        }
        let next = (cursor as isize + delta).rem_euclid(count as isize) as usize;
        self.state.update(cx, |state, _| state.select_cursor = next);
        cx.notify();
    }

    pub(crate) fn select_confirm(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.state.read(cx).open_select else {
            return;
        };
        if crate::app::font_picker::is_font_picker(id) {
            let cursor = self.state.read(cx).font_cursor;
            let rows = self.current_font_rows(cx);
            if let Some(family) = crate::app::font_picker::font_cursor_family(&rows, cursor) {
                self.commit_font_family(family, cx);
            }
            return;
        }
        let cursor = self.state.read(cx).select_cursor;
        self.choose_select(id, cursor, cx);
    }

    pub(crate) fn close_select(&mut self, cx: &mut Context<Self>) {
        self.reset_font_preview(cx);
        self.state.update(cx, |state, _| {
            state.open_select = None;
            state.font_search.clear();
            state.font_cursor = 0;
            state.font_favorites_only = false;
            state.more_open = false;
        });
        cx.notify();
    }

    /// Record which floating panels a press starts over.
    pub(crate) fn note_floating_panels_at_press(&mut self, cx: &Context<Self>) {
        self.panels_at_press = Some(OpenPanelsAtPress::read(self.state.read(cx)));
    }

    /// Dismiss every floating panel whose bounds do not contain `position`.
    pub(crate) fn dismiss_floating_panels_at(
        &mut self,
        position: gpui_kit::Point<gpui_kit::Pixels>,
        cx: &mut Context<Self>,
    ) {
        let Some(pressed) = self.panels_at_press.take() else {
            return;
        };
        let (select, more, stroke, fill, text_stroke, ratio, unit, layers_opacity) = {
            let state = self.state.read(cx);
            let outside = |bounds: Option<gpui_kit::Bounds<gpui_kit::Pixels>>| {
                !bounds.is_some_and(|bounds| bounds.contains(&position))
            };
            (
                pressed.select.is_some()
                    && state.open_select == pressed.select
                    && outside(state.bounds.select_panel.get()),
                pressed.more && state.more_open && outside(state.bounds.more_panel.get()),
                pressed.stroke
                    && state.stroke_popover_open
                    && outside(state.bounds.stroke_panel.get()),
                pressed.fill && state.fill_popover_open && outside(state.bounds.fill_panel.get()),
                pressed.text_stroke
                    && state.text_stroke_popover_open
                    && outside(state.bounds.text_stroke_panel.get()),
                pressed.crop_ratio
                    && state.crop.ratio_open
                    && outside(state.bounds.crop_ratio.get()),
                pressed.crop_unit && state.crop.unit_open && outside(state.bounds.crop_unit.get()),
                pressed.layers_opacity
                    && state.layers_opacity_open
                    && outside(state.bounds.layers_opacity_panel.get()),
            )
        };
        if select {
            self.close_select(cx);
        }
        if more {
            self.state.update(cx, |state, _| state.more_open = false);
            cx.notify();
        }
        if stroke {
            self.close_stroke_popover(cx);
        }
        if fill {
            self.close_fill_popover(cx);
        }
        if text_stroke {
            self.close_text_stroke_popover(cx);
        }
        if ratio || unit {
            self.state.update(cx, |state, _| {
                if ratio {
                    state.crop.ratio_open = false;
                }
                if unit {
                    state.crop.unit_open = false;
                }
            });
            cx.notify();
        }
        if layers_opacity {
            self.finish_slider_drag_if_any(cx);
            self.state
                .update(cx, |state, _| state.layers_opacity_open = false);
            cx.notify();
        }
    }

    /// The option bar's `MoreDropdown`: independent of the select list so a
    /// preset list can open inside the panel without unmounting it.
    pub(crate) fn toggle_more_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let open = self.state.read(cx).more_open;
        // Clicking out of a live numeric field commits it in the 0.1 build;
        // without this, the field keeps showing its typed buffer after a menu
        // command changes the layer underneath it (e.g. Reset Transform).
        self.commit_num_field(cx);
        self.state.update(cx, |state, _| {
            state.more_open = !open;
            if state.more_open {
                state.open_select = None;
            }
        });
        if !open {
            window.focus(&self.canvas_focus_handle, cx);
        }
        cx.notify();
    }

    pub(crate) fn choose_select(&mut self, id: &'static str, index: usize, cx: &mut Context<Self>) {
        if matches!(id, "print-unit" | "print-paper" | "print-printer")
            && self
                .state
                .read(cx)
                .num_field
                .as_ref()
                .is_some_and(|field| field.id.starts_with("print-"))
        {
            self.commit_num_field(cx);
        }
        // The setter owns both fill fields, so keep the requested mode local
        // until its last-paint guard accepts the change.
        let fill_mode = (id == "opt-fill-mode").then_some(match index {
            1 => ShapeFillKind::Gradient,
            2 => ShapeFillKind::None,
            _ => ShapeFillKind::Solid,
        });
        self.state.update(cx, |state, _| {
            match id {
                "opt-gradient-type" => state.gradient_radial = index == 1,
                "opt-gradient-preset" => state.gradient_fg_transparent = index == 1,
                "opt-select-shape" => {
                    state.selection_shape = if index == 1 {
                        crate::state::SelectionShape::Ellipse
                    } else {
                        crate::state::SelectionShape::Rect
                    };
                }
                "layer-blend" | "tab-export" | "settings-language" | "settings-gpu"
                | "settings-memory" | "settings-history" | "settings-autosave"
                | "export-format" | "tab-overflow" => {
                    // Applied after the panel closes; see the arms below.
                }
                "print-unit" => {
                    if let Some(code) = ["mm", "cm", "in", "px"].get(index) {
                        state.print.unit = (*code).to_string();
                    }
                    state.print.unit_open = false;
                }
                "crop-guide" => {
                    if let Some(guide) = crate::crop_geometry::CropGuides::ALL.get(index) {
                        state.crop.guides = *guide;
                    }
                }
                "print-paper" => {
                    let papers = crate::app::active_print_papers(&state.print);
                    state.print.paper = index.min(papers.len().saturating_sub(1));
                    let (page_w, page_h) = crate::app::oriented_paper_mm(
                        &papers[state.print.paper],
                        state.print.landscape,
                    );
                    state.print.margins_mm = state
                        .print
                        .margins_mm
                        .clamp(0.0, crate::app::max_print_margin_mm(page_w, page_h));
                    state.print.paper_open = false;
                }
                "print-printer" => {
                    state.print.printer = index;
                    state.print.printer_open = false;
                }
                "opt-shape-kind" => {
                    state.shape_kind = match index {
                        1 => ShapeKind::Ellipse,
                        2 => ShapeKind::Line,
                        3 => ShapeKind::Triangle,
                        4 => ShapeKind::Star,
                        5 => ShapeKind::BlockArrow,
                        6 => ShapeKind::Heart,
                        7 => ShapeKind::Diamond,
                        8 => ShapeKind::SpeechBubble,
                        9 => ShapeKind::Hexagon,
                        _ => ShapeKind::Rect,
                    };
                    // Choosing a kind clears the arrow head for every
                    // preset except the dedicated Arrow entry.
                    state.shape_arrow_head = false;
                }
                _ => {}
            }
            state.open_select = None;
        });
        if id == "opt-weight" {
            let weight = crate::app::tool_settings::TEXT_WEIGHTS
                .get(index)
                .copied()
                .unwrap_or(400.0);
            if let Err(error) = self.set_text_font_weight(weight, cx) {
                self.set_status_error(Some(format!("Text: {error}")), cx);
            }
        }
        if id == "prop-text-weight" {
            let weight = crate::app::tool_settings::TEXT_WEIGHTS
                .get(index)
                .copied()
                .unwrap_or(400.0);
            if let Err(error) = self.set_text_font_weight(weight, cx) {
                self.set_status_error(Some(format!("Text: {error}")), cx);
            }
        }
        if matches!(id, "opt-font-family" | "prop-text-font")
            && let Some(family) = crate::app::text::font_families().get(index).cloned()
            && let Err(error) = self.set_text_font_family(family, cx)
        {
            self.set_status_error(Some(format!("Text: {error}")), cx);
        }
        if matches!(id, "opt-box-mode" | "prop-text-box-mode") {
            self.set_text_box_mode(index == 1, cx);
        }
        if id == "opt-shape-kind" && self.state.read(cx).selected_shape.is_some() {
            let kind = self.state.read(cx).shape_kind;
            let line = kind == photrez_core::document::layer_params::ShapeKind::Line;
            if let Err(error) = self.edit_selected_shape(cx, |params| {
                params.kind = kind;
                params.arrow_head = false;
                if line {
                    // A Line renders its stroke, never a gradient fill. Keep
                    // the same Solid fallback the fill-mode control uses, but
                    // do not turn a stroke-only shape into a filled one.
                    line_fill_fallback(&mut params.fill);
                }
            }) {
                self.set_status_error(Some(format!("Shape: {error}")), cx);
            }
        }
        if let Some(mode) = fill_mode {
            self.set_shape_fill_mode(mode, cx);
        }
        // The shared gradient ids also drive the raster tool. Only the Shape
        // tool may edit a selected shape's own gradient; otherwise the paint
        // defaults set above are the whole change.
        if matches!(id, "opt-gradient-type" | "opt-gradient-preset")
            && self.state.read(cx).active_tool == crate::state::ToolId::Shape
        {
            // A selection id can change without refreshing the projection;
            // refresh so the guard below reads the layer actually being edited.
            self.project_layers(cx);
        }
        if matches!(id, "opt-gradient-type" | "opt-gradient-preset")
            && self.state.read(cx).active_tool == crate::state::ToolId::Shape
            && self
                .state
                .read(cx)
                .selected_shape
                .as_ref()
                .is_some_and(|params| params.fill.kind == ShapeFillKind::Gradient)
        {
            let state = self.state.read(cx);
            if id == "opt-gradient-type" {
                self.set_shape_gradient_type(state.gradient_radial, cx);
            } else {
                self.set_shape_gradient_preset(state.gradient_fg_transparent, cx);
            }
        }
        if id == "resize-unit" || id == "resize-unit-h" {
            let unit = crate::units::DimensionUnit::ALL
                .get(index)
                .copied()
                .unwrap_or_default();
            self.set_resize_unit(unit, cx);
        }
        if id == "opt-brush-preset" {
            const BRUSH: [usize; 4] = [0, 1, 2, 3];
            const ERASER: [usize; 6] = [0, 1, 2, 3, 4, 5];
            let eraser = self.state.read(cx).active_tool == crate::state::ToolId::Eraser;
            let table: &[usize] = if eraser { &ERASER } else { &BRUSH };
            if let Some(global) = table.get(index) {
                self.apply_brush_preset(*global, cx);
            }
        }
        if id == "layer-blend" {
            self.set_selected_blend(index, cx);
        }
        if id == "tab-overflow" {
            let target = self.document_tabs.get(index).cloned();
            if let Some(target) = target
                && let Err(error) = self.activate_document(&target, cx)
            {
                self.set_status_error(Some(format!("Tab: {error}")), cx);
            }
        }
        if id == "print-printer" {
            // A new printer driver means the paper list is asked again.
            self.refresh_print_papers(cx);
        }
        if id == "tab-export" {
            // The quick items open the Export dialog with the format preset;
            // the save path itself stays an approved, user-picked target.
            if let Some(format) = [
                crate::state::ExportFormat::Png,
                crate::state::ExportFormat::Jpeg,
                crate::state::ExportFormat::WebP,
            ]
            .get(index)
            {
                self.open_export_dialog(Some(*format), cx);
            } else {
                self.export_document_action(&crate::app::ExportDocument, cx);
            }
        }
        if id == "settings-language"
            && let Some(locale) = crate::i18n::locales().get(index)
        {
            self.choose_settings_language(*locale, cx);
        }
        if id == "settings-gpu" {
            let mode = if index == 1 {
                photrez_gpu::ViewportMode::Cpu
            } else {
                photrez_gpu::ViewportMode::Auto
            };
            self.set_gpu_viewport_mode(mode, cx);
        }
        if id == "settings-memory" {
            const MIB: [Option<u32>; 5] = [None, Some(1024), Some(2048), Some(4096), Some(8192)];
            self.set_memory_limit(MIB.get(index).copied().flatten(), cx);
        }
        if id == "settings-history" {
            const STATES: [usize; 4] = [25, 50, 100, 200];
            if let Some(states) = STATES.get(index) {
                self.set_history_states(*states, cx);
            }
        }
        if id == "settings-autosave"
            && let Some(secs) = crate::services::autosave::INTERVAL_CHOICES.get(index)
        {
            self.set_autosave_interval(*secs, cx);
        }
        if id == "export-format" {
            let format = [
                crate::state::ExportFormat::Png,
                crate::state::ExportFormat::Jpeg,
                crate::state::ExportFormat::WebP,
            ]
            .get(index)
            .cloned();
            if let Some(format) = format {
                self.state.update(cx, |state, _| {
                    state.export_format = format;
                    state.export_format_open = false;
                });
            }
        }
        cx.notify();
    }
}

#[cfg(test)]
mod gradient_target_tests {
    /// RED: a selected gradient shape was edited even while the raster
    /// Gradient tool was active. GREEN: shape setters run only for the Shape
    /// tool, so a raster selection changes the paint defaults alone.
    #[test]
    fn shared_gradient_selectors_edit_shapes_only_for_the_shape_tool() {
        let source = include_str!("select.rs");
        let mut segments =
            source.split("if matches!(id, \"opt-gradient-type\" | \"opt-gradient-preset\")");
        let refresh = segments.nth(1).expect("gradient refresh branch");
        assert!(
            refresh.contains("project_layers(cx)"),
            "the projection refreshes before the gradient guard reads it"
        );
        let guard = segments
            .next()
            .expect("gradient dispatch branch")
            .split("let state = self.state.read(cx);")
            .next()
            .expect("gradient guard");
        assert!(guard.contains("active_tool == crate::state::ToolId::Shape"));
        assert!(guard.contains("selected_shape"));
    }

    /// RED: switching a stroke-only shape to Line forced `Solid`, and switching
    /// back to Rectangle kept it filled. GREEN: only a gradient fill is
    /// converted, so an empty fill survives the round trip.
    #[test]
    fn line_keeps_a_stroke_only_fill_unfilled() {
        use photrez_core::document::layer_params::{ShapeFill, ShapeFillKind};

        let mut empty = ShapeFill::default();
        super::line_fill_fallback(&mut empty);
        assert_eq!(empty.kind, ShapeFillKind::None);

        let mut gradient = ShapeFill {
            kind: ShapeFillKind::Gradient,
            ..ShapeFill::default()
        };
        super::line_fill_fallback(&mut gradient);
        assert_eq!(gradient.kind, ShapeFillKind::Solid);
        assert_eq!(gradient.gradient, None);
    }

    /// An opaque second stop survives when a reversed transparent gradient
    /// put its zero-alpha first stop in `fill.color`.
    #[test]
    fn line_fallback_skips_a_transparent_first_stop() {
        use photrez_core::document::layer_params::{
            ShapeFill, ShapeFillKind, ShapeGradient, ShapeGradientKind, ShapeGradientStop,
        };

        let stops = |first: &str, second: &str| ShapeGradient {
            kind: ShapeGradientKind::Linear,
            start: [0.0, 0.0],
            end: [1.0, 0.0],
            radius: 0.0,
            stops: vec![
                ShapeGradientStop {
                    position: 0.0,
                    color: first.to_owned(),
                },
                ShapeGradientStop {
                    position: 1.0,
                    color: second.to_owned(),
                },
            ],
        };

        let mut reversed_transparent = ShapeFill {
            kind: ShapeFillKind::Gradient,
            color: "#11223300".to_owned(),
            gradient: Some(stops("#11223300", "#445566")),
        };
        super::line_fill_fallback(&mut reversed_transparent);
        assert_eq!(reversed_transparent.color, "#445566");

        let mut reversed_opaque = ShapeFill {
            kind: ShapeFillKind::Gradient,
            color: "#112233".to_owned(),
            gradient: Some(stops("#112233", "#445566")),
        };
        super::line_fill_fallback(&mut reversed_opaque);
        assert_eq!(reversed_opaque.color, "#112233");
    }
}
