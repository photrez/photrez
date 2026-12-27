use gpui_kit::Context;
use photrez_core::document::layer_params::{
    BasicAdjustment, ShapeFillKind, ShapeGradient, ShapeGradientKind, ShapeGradientStop, ShapeKind,
    ShapeParams, TextAlign,
};
use photrez_core::protocol::{Command, TransformPatch};

use super::App;
use super::slider::adjustment_channel_mut;
use crate::state::{BrushSettings, ToolId};

pub(crate) const TEXT_WEIGHTS: [f64; 9] = [
    100.0, 200.0, 300.0, 400.0, 500.0, 600.0, 700.0, 800.0, 900.0,
];

/// Display labels for [`TEXT_WEIGHTS`], in the same order.
pub(crate) const TEXT_WEIGHT_LABELS: [&str; 9] = [
    "Thin",
    "ExtraLight",
    "Light",
    "Regular",
    "Medium",
    "SemiBold",
    "Bold",
    "ExtraBold",
    "Black",
]; // i18n-exempt: not in catalog

/// The [`TEXT_WEIGHTS`] slot of a weight value; Regular when it names none.
pub(crate) fn text_weight_index(weight: f64) -> usize {
    TEXT_WEIGHTS
        .iter()
        .position(|candidate| (candidate - weight).abs() < 1.0)
        .unwrap_or(3)
}

/// View → Snap (`Shift+Ctrl+;`), the shortcut the View menu advertises.
#[derive(Clone, PartialEq, Debug, Default, gpui_kit::Action)]
#[action(namespace = photrez, no_json)]
pub(crate) struct ToggleSnapAction;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BrushField {
    Size,
    Hardness,
    Opacity,
    Flow,
    Smoothing,
}

#[derive(Clone, Copy)]
pub(crate) enum Popover {
    Stroke,
    Fill,
    TextStroke,
}

impl Popover {
    fn is_open(self, state: &crate::state::AppState) -> bool {
        match self {
            Popover::Stroke => state.stroke_popover_open,
            Popover::Fill => state.fill_popover_open,
            Popover::TextStroke => state.text_stroke_popover_open,
        }
    }

    fn set_open(self, state: &mut crate::state::AppState, open: bool) {
        match self {
            Popover::Stroke => state.stroke_popover_open = open,
            Popover::Fill => state.fill_popover_open = open,
            Popover::TextStroke => state.text_stroke_popover_open = open,
        }
    }
}

/// `(size, hardness, opacity, flow, smoothing, eraser_only?)` per preset.
pub(crate) const BRUSH_PRESETS: [(f64, f64, f64, f64, f64, bool); 6] = [
    (20.0, 1.0, 1.0, 1.0, 0.0, false),
    (40.0, 0.15, 1.0, 1.0, 0.0, false),
    (5.0, 0.8, 1.0, 1.0, 10.0, false),
    (100.0, 0.0, 0.85, 0.65, 0.0, false),
    (30.0, 1.0, 1.0, 1.0, 0.0, true),
    (50.0, 0.15, 1.0, 0.85, 0.0, true),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ToolFlag {
    FillContiguous,
    GradientReverse,
    AutoCopyHex,
    ShapeArrowHead,
}

/// `to_hex` drops alpha; a transparent stop needs the four-byte form.
fn stop_hex(color: [u8; 4]) -> String {
    if color[3] == 255 {
        crate::palette::to_hex(color)
    } else {
        format!(
            "#{:02x}{:02x}{:02x}{:02x}",
            color[0], color[1], color[2], color[3]
        )
    }
}

/// Build the shape gradient from the paint colours and gradient flags that
/// the canvas tool already owns. No second set of stops is stored in state.
pub(crate) fn shape_gradient_from_paint(
    state: &crate::state::AppState,
    width: f64,
    height: f64,
    stored: Option<&ShapeGradient>,
) -> ShapeGradient {
    let mut first = state.fg_color;
    let mut second = state.bg_color;
    if state.gradient_fg_transparent {
        // Fade the foreground into itself, and set the transparent stop before
        // Reverse swaps the two ends; the ordinary preset keeps the foreground/background pair.
        second = first;
        second[3] = 0;
    }
    if state.gradient_reverse {
        std::mem::swap(&mut first, &mut second);
    }
    let start = stored.map_or([0.0, 0.0], |gradient| gradient.start);
    let end = stored.map_or([width, height], |gradient| gradient.end);
    let radius = stored.map_or_else(
        || {
            if state.gradient_radial {
                // A radial gradient reaches its last stop at `end`, so the
                // default radius is the distance from the centre to that point.
                (end[0] - start[0]).hypot(end[1] - start[1])
            } else {
                width.min(height) / 2.0
            }
        },
        |gradient| gradient.radius,
    );
    ShapeGradient {
        kind: if state.gradient_radial {
            ShapeGradientKind::Radial
        } else {
            ShapeGradientKind::Linear
        },
        start,
        end,
        radius,
        stops: vec![
            ShapeGradientStop {
                position: 0.0,
                color: stop_hex(first),
            },
            ShapeGradientStop {
                position: 1.0,
                color: stop_hex(second),
            },
        ],
    }
}

/// Which gradient control changed, so unrelated edits keep the stored stops.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GradientEdit {
    /// Rebuild stops from the paint flags: a new gradient or a preset.
    Paint,
    /// Change the gradient type: keep stops, take the kind from the radial flag.
    KeepStops,
    /// Mirror the stored stops and their positions (Reverse).
    Reverse,
    /// Re-select Gradient on an existing shape: keep stops and kind.
    SelectMode,
}

/// A linear gradient may keep radius 0, but the renderer rejects a radial one, so a
/// type switch to Radial derives a radius from the stored start/end span (1.0 if the
/// two points coincide).
fn ensure_usable_gradient_radius(gradient: &mut ShapeGradient) {
    if gradient.kind == ShapeGradientKind::Radial && gradient.radius <= 0.0 {
        let reach =
            (gradient.end[0] - gradient.start[0]).hypot(gradient.end[1] - gradient.start[1]);
        gradient.radius = if reach > 0.0 { reach } else { 1.0 };
    }
}

/// Pick the gradient a control edit writes: a preset rebuilds stops from paint, and
/// every other edit with a stored gradient keeps its kind.
fn shape_gradient_for_edit(
    state: &crate::state::AppState,
    width: f64,
    height: f64,
    stored: Option<&ShapeGradient>,
    edit: GradientEdit,
) -> ShapeGradient {
    let mut gradient = match (edit, stored) {
        (
            GradientEdit::KeepStops | GradientEdit::Reverse | GradientEdit::SelectMode,
            Some(existing),
        ) => shape_gradient_from_stored(state, existing, edit),
        // A preset rebuilds stops from paint but keeps the stored kind.
        (GradientEdit::Paint, Some(existing)) => {
            let mut gradient = shape_gradient_from_paint(state, width, height, stored);
            gradient.kind = existing.kind.clone();
            gradient
        }
        // No stored gradient yet: construct one from the paint flags.
        _ => shape_gradient_from_paint(state, width, height, stored),
    };
    ensure_usable_gradient_radius(&mut gradient);
    gradient
}

/// Reverse mirrors each stop position and reverses the list; only a type change
/// takes the kind from the radial flag.
fn shape_gradient_from_stored(
    state: &crate::state::AppState,
    stored: &ShapeGradient,
    edit: GradientEdit,
) -> ShapeGradient {
    let kind = if edit == GradientEdit::KeepStops {
        if state.gradient_radial {
            ShapeGradientKind::Radial
        } else {
            ShapeGradientKind::Linear
        }
    } else {
        stored.kind.clone()
    };
    let stops = if edit == GradientEdit::Reverse {
        stored
            .stops
            .iter()
            .rev()
            .map(|stop| ShapeGradientStop {
                position: 1.0 - stop.position,
                color: stop.color.clone(),
            })
            .collect()
    } else {
        stored.stops.clone()
    };
    ShapeGradient {
        kind,
        stops,
        ..stored.clone()
    }
}

impl App {
    pub(crate) fn toggle_tool_flag(&mut self, flag: ToolFlag, cx: &mut Context<Self>) {
        let mut arrow = None;
        self.state.update(cx, |state, _| match flag {
            ToolFlag::FillContiguous => state.fill_contiguous = !state.fill_contiguous,
            ToolFlag::GradientReverse => state.gradient_reverse = !state.gradient_reverse,
            ToolFlag::AutoCopyHex => state.auto_copy_hex = !state.auto_copy_hex,
            ToolFlag::ShapeArrowHead => {
                state.shape_arrow_head = !state.shape_arrow_head;
                arrow = Some(state.shape_arrow_head);
            }
        });
        if let Some(value) = arrow {
            self.apply_shape_edit(cx, |params| params.arrow_head = value);
        }
        if flag == ToolFlag::AutoCopyHex
            && let Some(settings) = self.settings.as_ref()
        {
            let enabled = self.state.read(cx).auto_copy_hex;
            crate::services::clipboard::set_auto_copy_hex_enabled(settings, enabled);
        }
        if flag == ToolFlag::GradientReverse && self.state.read(cx).active_tool == ToolId::Shape {
            self.apply_shape_gradient(cx, GradientEdit::Reverse);
        }
        cx.notify();
    }

    /// Draw mode only changes the next-shape defaults, so there is no core edit.
    fn apply_shape_gradient(&mut self, cx: &mut Context<Self>, edit: GradientEdit) {
        // Read the gradient from the layer the edit lands on; the
        // selected_shape projection can lag behind the selection.
        let paint_state = self.state.read(cx).clone();
        self.apply_shape_edit(cx, |params| {
            // Line geometry has no gradient stroke; keep its foreground fill.
            if params.kind == ShapeKind::Line || params.fill.kind != ShapeFillKind::Gradient {
                return;
            }
            let gradient = shape_gradient_for_edit(
                &paint_state,
                params.width,
                params.height,
                params.fill.gradient.as_ref(),
                edit,
            );
            // The Line conversion reads fill.color, so keep the solid
            // fallback on the first stop.
            if let Some(first) = gradient.stops.first() {
                params.fill.color = first.color.clone();
            }
            params.fill.kind = ShapeFillKind::Gradient;
            params.fill.gradient = Some(gradient);
        });
    }

    /// Absolute tolerance edit from the Paint Bucket bar (0..255).
    pub(crate) fn set_fill_tolerance(
        &mut self,
        value: f64,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let value = value.round().clamp(0.0, 255.0) as u32;
        self.state
            .update(cx, |state, _| state.fill_tolerance = value);
        cx.notify();
        Ok(())
    }

    /// A shape layer is selected, so the controls read and write that layer
    /// instead of the next-shape defaults.
    fn is_shape_layer_selected(&self, cx: &Context<Self>) -> bool {
        self.state.read(cx).selected_shape.is_some()
    }

    /// Repeating an edit at its current value is a no-op so pointer ticks
    /// never stack history entries.
    pub(crate) fn edit_selected_shape(
        &mut self,
        cx: &mut Context<Self>,
        mutate: impl FnOnce(&mut ShapeParams),
    ) -> Result<(), String> {
        let (doc_id, layer) = self.selected_layer_for_cursor(cx)?;
        if layer.locked {
            return Err("the selected layer is locked".to_string());
        }
        let mut params = layer
            .shape_params
            .clone()
            .ok_or_else(|| "the selected layer is not a shape".to_string())?;
        let before = params.clone();
        mutate(&mut params);
        self.sync_shape_defaults(&params, cx);
        if params == before {
            return Ok(());
        }
        self.apply_core_command(
            &doc_id,
            Command::SetLayerParams {
                id: layer.id,
                shape_params: Some(params),
                text_data: None,
                name: None,
            },
            true,
            cx,
        )
    }

    /// Draw mode callers update the next-shape defaults before this call.
    fn apply_shape_edit(&mut self, cx: &mut Context<Self>, mutate: impl FnOnce(&mut ShapeParams)) {
        if !self.is_shape_layer_selected(cx) {
            return;
        }
        if let Err(error) = self.edit_selected_shape(cx, mutate) {
            self.set_status_error(Some(format!("Shape: {error}")), cx);
        }
    }

    fn sync_shape_defaults(&mut self, params: &ShapeParams, cx: &mut Context<Self>) {
        let color = crate::palette::parse_hex(&params.stroke.color);
        self.state.update(cx, |state, _| {
            state.shape_kind = params.kind;
            state.shape_fill_mode = params.fill.kind;
            state.shape_fill = params.fill.kind != ShapeFillKind::None;
            if let Some(gradient) = params.fill.gradient.as_ref() {
                state.gradient_radial = gradient.kind == ShapeGradientKind::Radial;
            }
            state.shape_stroke = params.stroke.enabled;
            state.shape_stroke_width = params.stroke.width;
            if let Some(color) = color {
                state.shape_stroke_color = color;
            }
            state.shape_radius = params.radius;
            state.shape_arrow_head = params.arrow_head;
        });
    }

    /// Fill cannot leave with stroke: the last paint stays.
    pub(crate) fn set_shape_fill_mode(&mut self, mode: ShapeFillKind, cx: &mut Context<Self>) {
        let (_, stroke) = self.effective_shape_paint(cx);
        if mode == ShapeFillKind::None && !stroke {
            return;
        }
        self.state.update(cx, |state, _| {
            state.shape_fill_mode = mode;
            state.shape_fill = mode != ShapeFillKind::None;
        });
        // Read params from the target layer inside the mutation, not the lagging
        // selected_shape projection; re-selecting Gradient keeps its stored stops.
        let paint_state = self.state.read(cx).clone();
        self.apply_shape_edit(cx, |params| match mode {
            ShapeFillKind::Solid => {
                params.fill.kind = ShapeFillKind::Solid;
                params.fill.gradient = None;
            }
            ShapeFillKind::Gradient if params.kind == ShapeKind::Line => {
                // Line strokes have no gradient fill; keep the foreground.
                params.fill.kind = ShapeFillKind::Solid;
                params.fill.gradient = None;
            }
            ShapeFillKind::Gradient => {
                let gradient = match params.fill.gradient.as_ref() {
                    Some(existing) => {
                        shape_gradient_from_stored(&paint_state, existing, GradientEdit::SelectMode)
                    }
                    None => {
                        shape_gradient_from_paint(&paint_state, params.width, params.height, None)
                    }
                };
                if let Some(first) = gradient.stops.first() {
                    params.fill.color = first.color.clone();
                }
                params.fill.kind = ShapeFillKind::Gradient;
                params.fill.gradient = Some(gradient);
            }
            ShapeFillKind::None => {
                params.fill.kind = ShapeFillKind::None;
                params.fill.gradient = None;
            }
        });
        cx.notify();
    }

    /// Type changes keep the stored stops; a preset rebuilds them from paint.
    pub(crate) fn set_shape_gradient_type(&mut self, radial: bool, cx: &mut Context<Self>) {
        self.state
            .update(cx, |state, _| state.gradient_radial = radial);
        self.apply_shape_gradient(cx, GradientEdit::KeepStops);
        cx.notify();
    }

    pub(crate) fn set_shape_gradient_preset(&mut self, transparent: bool, cx: &mut Context<Self>) {
        self.state
            .update(cx, |state, _| state.gradient_fg_transparent = transparent);
        self.apply_shape_gradient(cx, GradientEdit::Paint);
        cx.notify();
    }

    /// Stroke toggle, same last-paint guard.
    pub(crate) fn toggle_shape_stroke(&mut self, cx: &mut Context<Self>) {
        let (fill, stroke) = self.effective_shape_paint(cx);
        if stroke && !fill {
            return;
        }
        let next = !stroke;
        self.state.update(cx, |state, _| state.shape_stroke = next);
        self.apply_shape_edit(cx, |params| params.stroke.enabled = next);
        cx.notify();
    }

    /// `(fill, stroke)` as the bar shows them: the layer's values in edit
    /// mode, the next-shape defaults otherwise.
    fn effective_shape_paint(&self, cx: &Context<Self>) -> (bool, bool) {
        let state = self.state.read(cx);
        match state.selected_shape.as_ref() {
            Some(params) => (
                params.fill.kind != ShapeFillKind::None,
                params.stroke.enabled,
            ),
            None => (state.shape_fill, state.shape_stroke),
        }
    }

    /// Absolute corner radius from the bar's field, clamped 0..100.
    pub(crate) fn set_shape_radius(
        &mut self,
        value: f64,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let value = value.clamp(0.0, 100.0);
        self.state.update(cx, |state, _| state.shape_radius = value);
        self.apply_shape_edit(cx, |params| params.radius = value);
        cx.notify();
        Ok(())
    }

    /// Outline width from the stroke popover, whose input is `min 1` and
    /// `max 200`.
    pub(crate) fn set_shape_stroke_width(
        &mut self,
        value: f64,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let value = value.clamp(1.0, 200.0);
        self.state
            .update(cx, |state, _| state.shape_stroke_width = value);
        self.apply_shape_edit(cx, |params| params.stroke.width = value);
        cx.notify();
        Ok(())
    }

    /// A stroke-colour pick in edit mode also keeps the outline on.
    pub(crate) fn set_shape_stroke_color(&mut self, color: [u8; 4], cx: &mut Context<Self>) {
        let hex = crate::palette::to_hex(color);
        self.state.update(cx, |state, _| {
            state.shape_stroke_color = color;
            state.shape_stroke = true;
        });
        self.apply_shape_edit(cx, |params| {
            params.stroke.color = hex;
            params.stroke.enabled = true;
        });
        cx.notify();
    }

    /// The paint foreground follows, and the chosen colour forces a solid fill.
    pub(crate) fn set_shape_fill_color(&mut self, color: [u8; 4], cx: &mut Context<Self>) {
        let hex = crate::palette::to_hex(color);
        self.state.update(cx, |state, _| {
            state.fg_color = color;
            state.shape_fill = true;
            state.shape_fill_mode = ShapeFillKind::Solid;
        });
        self.apply_shape_edit(cx, |params| {
            set_shape_fill_color_params(params, hex);
        });
        cx.notify();
    }

    /// The stroke pill toggles the popover, not the outline.
    pub(crate) fn toggle_popover(
        &mut self,
        which: Popover,
        window: &mut gpui_kit::Window,
        cx: &mut Context<Self>,
    ) {
        let open = which.is_open(self.state.read(cx));
        self.state
            .update(cx, |state, _| which.set_open(state, !open));
        if !open {
            // Escape is bound in the Canvas context, so keep it active.
            window.focus(&self.canvas_focus_handle, cx);
        }
        cx.notify();
    }

    pub(crate) fn close_popover(&mut self, which: Popover, cx: &mut Context<Self>) {
        if !which.is_open(self.state.read(cx)) {
            return;
        }
        self.state
            .update(cx, |state, _| which.set_open(state, false));
        cx.notify();
    }

    pub(crate) fn toggle_stroke_popover(
        &mut self,
        window: &mut gpui_kit::Window,
        cx: &mut Context<Self>,
    ) {
        self.toggle_popover(Popover::Stroke, window, cx);
    }

    pub(crate) fn close_stroke_popover(&mut self, cx: &mut Context<Self>) {
        self.close_popover(Popover::Stroke, cx);
    }

    pub(crate) fn toggle_fill_popover(
        &mut self,
        window: &mut gpui_kit::Window,
        cx: &mut Context<Self>,
    ) {
        self.toggle_popover(Popover::Fill, window, cx);
    }

    pub(crate) fn close_fill_popover(&mut self, cx: &mut Context<Self>) {
        self.close_popover(Popover::Fill, cx);
    }

    /// Preset entries marked eraser-only are skipped while the brush is active.
    pub(crate) fn apply_brush_preset(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(&(size, hardness, opacity, flow, smoothing, eraser_only)) =
            BRUSH_PRESETS.get(index)
        else {
            return;
        };
        let eraser = self.state.read(cx).active_tool == crate::state::ToolId::Eraser;
        if eraser_only && !eraser {
            return;
        }
        let preset = BrushSettings {
            size,
            hardness,
            opacity,
            flow,
            smoothing,
        };
        self.state.update(cx, |state, _| {
            if eraser {
                state.eraser_preset_index = index;
                state.eraser = preset;
            } else {
                state.brush_preset_index = index;
                state.brush = preset;
            }
        });
        cx.notify();
    }

    /// The selected layer only accepts adjustments when unlocked and raster.
    pub(crate) fn selected_adjustable_layer(
        &self,
        cx: &Context<Self>,
    ) -> Result<(String, photrez_core::document::content::PtzLayer), String> {
        let (doc_id, layer) = self.selected_layer_for_cursor(cx)?;
        if layer.locked {
            return Err("the layer is locked".to_string());
        }
        // The target's own pixel store: the projected flag can lag a selection.
        let has_pixels = self.sessions.get(&doc_id).is_some_and(|session| {
            session
                .loaded_document()
                .document
                .get_layer(&layer.id)
                .is_some()
        });
        if !has_pixels {
            return Err("the layer has no pixels to adjust".to_string());
        }
        Ok((doc_id, layer))
    }

    /// Adjustments panel sliders write one channel, clamped to -100..=100.
    pub(crate) fn set_selected_adjustment(
        &mut self,
        channel: u8,
        value: f64,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let (doc_id, layer) = self.selected_adjustable_layer(cx)?;
        let mut adjustment = layer.basic_adjustment.clone().unwrap_or_default();
        let value = value.clamp(-100.0, 100.0);
        let channel_value = adjustment_channel_mut(&mut adjustment, channel);
        if *channel_value == value {
            return Ok(());
        }
        *channel_value = value;
        self.apply_core_command(
            &doc_id,
            Command::SetAdjustment {
                id: layer.id,
                adjustment: Some(BasicAdjustment {
                    brightness: adjustment.brightness,
                    contrast: adjustment.contrast,
                    saturation: adjustment.saturation,
                }),
            },
            true,
            cx,
        )
    }

    pub(crate) fn reset_selected_adjustment(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let (doc_id, layer) = self.selected_adjustable_layer(cx)?;
        self.apply_core_command(
            &doc_id,
            Command::SetAdjustment {
                id: layer.id,
                adjustment: None,
            },
            true,
            cx,
        )
    }

    pub(crate) fn toggle_snap(&mut self, cx: &mut Context<Self>) {
        self.state
            .update(cx, |state, _| state.snap_enabled = !state.snap_enabled);
        cx.notify();
    }

    pub(crate) fn toggle_snap_to_layers(&mut self, cx: &mut Context<Self>) {
        self.state
            .update(cx, |state, _| state.snap_to_layers = !state.snap_to_layers);
        cx.notify();
    }

    pub(crate) fn toggle_snap_to_canvas(&mut self, cx: &mut Context<Self>) {
        self.state
            .update(cx, |state, _| state.snap_to_canvas = !state.snap_to_canvas);
        cx.notify();
    }

    pub(crate) fn toggle_snap_action(&mut self, _: &ToggleSnapAction, cx: &mut Context<Self>) {
        self.toggle_snap(cx);
    }

    pub(crate) fn toggle_move_auto_select(&mut self, cx: &mut Context<Self>) {
        self.state.update(cx, |state, _| {
            state.move_auto_select = !state.move_auto_select
        });
        cx.notify();
    }

    pub(crate) fn toggle_transform_controls(&mut self, cx: &mut Context<Self>) {
        self.state.update(cx, |state, _| {
            state.show_transform_controls = !state.show_transform_controls
        });
        cx.notify();
    }

    /// Shared by the Move bar's ratio button and the Properties panel's link.
    pub(crate) fn toggle_constrain_ratio(&mut self, cx: &mut Context<Self>) {
        self.state.update(cx, |state, _| {
            state.constrain_ratio = !state.constrain_ratio
        });
        cx.notify();
    }

    /// Groups are independent, so opening one leaves the others as they were.
    pub(crate) fn toggle_adjustment_section(&mut self, id: &'static str, cx: &mut Context<Self>) {
        self.state.update(cx, |state, _| {
            let index = state
                .open_adjustment_sections
                .iter()
                .position(|open| open == id);
            match index {
                Some(index) => {
                    state.open_adjustment_sections.remove(index);
                }
                None => state.open_adjustment_sections.push(id.to_string()),
            }
        });
        cx.notify();
    }

    pub(crate) fn flip_selected_layer(
        &mut self,
        horizontal: bool,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let (doc_id, layer) = self.selected_layer_for_cursor(cx)?;
        if layer.locked || layer.is_background == Some(true) {
            return Ok(());
        }
        let mut transform = layer.transform.clone();
        if horizontal {
            transform.flip_h = !transform.flip_h;
        } else {
            transform.flip_v = !transform.flip_v;
        }
        self.apply_core_command(
            &doc_id,
            Command::TransformLayer {
                id: layer.id.clone(),
                transform: TransformPatch {
                    x: transform.x,
                    y: transform.y,
                    scale_x: transform.scale_x,
                    scale_y: transform.scale_y,
                    rotation: transform.rotation,
                    flip_h: Some(transform.flip_h),
                    flip_v: Some(transform.flip_v),
                },
            },
            true,
            cx,
        )
    }

    /// The text bar's edit mode: an active text edit session or a selected text layer.
    fn is_text_layer_selected(&self, cx: &Context<Self>) -> bool {
        let state = self.state.read(cx);
        state.text_edit.is_some()
            || (!state.selected_layers.is_empty()
                && state.selected_layer_type.as_deref() == Some("text"))
    }

    /// Edits the selected text layer (or active text edit draft) and syncs next-text defaults.
    pub(crate) fn edit_selected_text(
        &mut self,
        cx: &mut Context<Self>,
        mutate: impl FnOnce(&mut photrez_core::document::layer_params::TextData),
    ) -> Result<(), String> {
        if let Some(mut draft) = self
            .state
            .read(cx)
            .text_edit
            .as_ref()
            .map(|session| session.data.clone())
        {
            let before = draft.clone();
            mutate(&mut draft);
            self.sync_text_defaults(&draft, cx);
            if draft == before {
                return Ok(());
            }
            self.state.update(cx, |state, _| {
                if let Some(session) = state.text_edit.as_mut() {
                    session.data = draft.clone();
                }
            });
            self.refresh_text_preview(cx);
            return Ok(());
        }
        let (doc_id, layer) = self.selected_layer_for_cursor(cx)?;
        if layer.locked {
            return Err("the selected layer is locked".to_string());
        }
        let mut data = layer
            .text_data
            .clone()
            .ok_or_else(|| "the selected layer is not text".to_string())?;
        let before = data.clone();
        mutate(&mut data);
        self.sync_text_defaults(&data, cx);
        // Repeating an edit at its current value is a no-op so pointer ticks
        // never stack history entries.
        if data == before {
            return Ok(());
        }
        self.apply_core_command(
            &doc_id,
            Command::SetLayerParams {
                id: layer.id,
                shape_params: None,
                text_data: Some(data),
                name: None,
            },
            true,
            cx,
        )?;
        Ok(())
    }

    pub(crate) fn sync_text_defaults(
        &mut self,
        data: &photrez_core::document::layer_params::TextData,
        cx: &mut Context<Self>,
    ) {
        self.state.update(cx, |state, _| {
            let italic =
                data.font_style == photrez_core::document::layer_params::TextFontStyle::Italic;
            let underline = data.underline.unwrap_or(false);
            let strikethrough = data.strikethrough.unwrap_or(false);
            let uppercase = data.uppercase.unwrap_or(false);
            let stroke_align = data
                .stroke
                .align
                .unwrap_or(photrez_core::document::layer_params::TextStrokeAlign::Outside);
            let stroke_color = crate::palette::parse_hex(&data.stroke.color);
            let text_color = crate::palette::parse_hex(&data.color);
            state.text_font_family = data.font_family.clone();
            state.text_font_size = data.font_size;
            state.text_font_weight = data.font_weight;
            state.text_italic = italic;
            state.text_align = data.align;
            state.text_underline = underline;
            state.text_strikethrough = strikethrough;
            state.text_uppercase = uppercase;
            state.text_stroke_width = data.stroke.width;
            state.text_stroke_align = stroke_align;
            if let Some(color) = stroke_color {
                state.text_stroke_color = color;
            }
            // Mirror into selected_text_* so the text option bar reflects active draft edits live.
            state.selected_text_font_family = Some(data.font_family.clone());
            state.selected_text_font_size = data.font_size;
            state.selected_text_font_weight = data.font_weight;
            state.selected_text_italic = italic;
            state.selected_text_align = data.align;
            state.selected_text_underline = underline;
            state.selected_text_strikethrough = strikethrough;
            state.selected_text_uppercase = uppercase;
            state.selected_text_box_mode = data.box_mode.clone();
            state.selected_text_stroke_width = data.stroke.width;
            state.selected_text_stroke_align = stroke_align;
            state.selected_text_stroke_color = stroke_color;
            if text_color.is_some() {
                state.selected_text_color = text_color;
            }
        });
    }

    /// Hardness, strength and flow to 100 %, preset cleared to Custom.
    pub(crate) fn eraser_full_strength(&mut self, cx: &mut Context<Self>) {
        self.state.update(cx, |state, _| {
            state.eraser.hardness = 1.0;
            state.eraser.opacity = 1.0;
            state.eraser.flow = 1.0;
            state.eraser_preset_index = usize::MAX;
        });
        cx.notify();
    }

    /// Percent fields arrive as 0..100 and are stored as 0..1.
    pub(crate) fn set_brush_value(
        &mut self,
        field: BrushField,
        value: f64,
        cx: &mut Context<Self>,
    ) {
        let eraser = self.state.read(cx).active_tool == crate::state::ToolId::Eraser;
        self.state.update(cx, |state, _| {
            if eraser {
                state.eraser_preset_index = usize::MAX;
            } else {
                state.brush_preset_index = usize::MAX;
            }
            let settings = if eraser {
                &mut state.eraser
            } else {
                &mut state.brush
            };
            match field {
                BrushField::Size => settings.size = value.clamp(1.0, 2000.0),
                BrushField::Hardness => settings.hardness = (value / 100.0).clamp(0.0, 1.0),
                BrushField::Opacity => settings.opacity = (value / 100.0).clamp(0.0, 1.0),
                BrushField::Flow => settings.flow = (value / 100.0).clamp(0.0, 1.0),
                BrushField::Smoothing => settings.smoothing = value.clamp(0.0, 100.0),
            }
        });
        cx.notify();
    }

    /// Absolute size edit from the inline field, clamped 1..2000.
    pub(crate) fn set_text_font_size(
        &mut self,
        value: f64,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let value = value.clamp(1.0, 2000.0);
        if !self.is_text_layer_selected(cx) {
            self.state.update(cx, |state, _| {
                state.text_font_size = value;
                state.text_font_size_custom = true;
            });
            cx.notify();
            return Ok(());
        }
        self.state
            .update(cx, |state, _| state.text_font_size_custom = true);
        self.edit_selected_text(cx, |data| data.font_size = value)?;
        cx.notify();
        Ok(())
    }

    /// The canvas-relative default text size: 5% of document height, bounded.
    pub(crate) fn smart_text_font_size(&self) -> f64 {
        self.active_document_size()
            .map(|(_, height)| height)
            .map(|height| (height * 0.05).clamp(24.0, 240.0).round())
            .unwrap_or(48.0)
    }

    /// Keep the size field honest while the user has not overridden it.
    pub(crate) fn refresh_smart_text_size(&mut self, cx: &mut Context<Self>) {
        if self.state.read(cx).text_font_size_custom {
            return;
        }
        let size = self.smart_text_font_size();
        self.state
            .update(cx, |state, _| state.text_font_size = size);
    }

    pub(crate) fn set_text_font_weight(
        &mut self,
        value: f64,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let value = value.clamp(100.0, 900.0);
        if !self.is_text_layer_selected(cx) {
            self.state
                .update(cx, |state, _| state.text_font_weight = value);
            cx.notify();
            return Ok(());
        }
        self.edit_selected_text(cx, |data| data.font_weight = value)
    }

    pub(crate) fn set_text_line_height(
        &mut self,
        value: f64,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if !self.is_text_layer_selected(cx) {
            return Ok(());
        }
        let value = value.clamp(0.1, 10.0);
        self.edit_selected_text(cx, |data| data.line_height = value)
    }

    pub(crate) fn set_text_letter_spacing(
        &mut self,
        value: f64,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if !self.is_text_layer_selected(cx) {
            return Ok(());
        }
        let value = value.clamp(-200.0, 200.0);
        self.edit_selected_text(cx, |data| data.letter_spacing = value)
    }

    /// Box Mode from the bar or inspector: layer and live session take it, preview repaints.
    pub(crate) fn set_text_box_mode(&mut self, area: bool, cx: &mut Context<Self>) {
        use photrez_core::document::layer_params::TextBoxMode;
        self.state.update(cx, |state, _| {
            state.selected_text_box_mode = if area {
                TextBoxMode::Area
            } else {
                TextBoxMode::Point
            };
        });
        if self.is_text_layer_selected(cx)
            && let Err(error) = self.edit_selected_text(cx, |data| {
                crate::app::text::apply_text_box_mode(data, area);
            })
        {
            self.set_status_error(Some(format!("Text: {error}")), cx);
        }
        let selected_core = self.selected_layer(cx).ok().map(|(_, layer)| layer.id);
        self.state.update(cx, |state, _| {
            if let Some(session) = state.text_edit.as_mut()
                && Some(&session.layer_id) == selected_core.as_ref()
            {
                crate::app::text::apply_text_box_mode(&mut session.data, area);
            }
        });
        self.refresh_text_preview(cx);
        cx.notify();
    }

    /// Font family from the bar or inspector: defaults, live session and committed layer.
    pub(crate) fn set_text_font_family(
        &mut self,
        family: String,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        self.state.update(cx, |state, _| {
            state.text_font_family = family.clone();
        });
        if self.is_text_layer_selected(cx) {
            return self.edit_selected_text(cx, |data| data.font_family = family);
        }
        self.state.update(cx, |state, _| {
            if let Some(session) = state.text_edit.as_mut() {
                session.data.font_family = family.clone();
            }
        });
        self.refresh_text_preview(cx);
        cx.notify();
        Ok(())
    }

    pub(crate) fn toggle_text_italic(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        if !self.is_text_layer_selected(cx) {
            self.state
                .update(cx, |state, _| state.text_italic = !state.text_italic);
            cx.notify();
            return Ok(());
        }
        self.edit_selected_text(cx, |data| {
            data.font_style = match data.font_style {
                photrez_core::document::layer_params::TextFontStyle::Italic => {
                    photrez_core::document::layer_params::TextFontStyle::Normal
                }
                _ => photrez_core::document::layer_params::TextFontStyle::Italic,
            };
        })?;
        cx.notify();
        Ok(())
    }

    pub(crate) fn set_text_align(
        &mut self,
        align: TextAlign,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if !self.is_text_layer_selected(cx) {
            self.state.update(cx, |state, _| state.text_align = align);
            cx.notify();
            return Ok(());
        }
        self.edit_selected_text(cx, |data| {
            data.align = align;
        })
    }

    pub(crate) fn toggle_text_underline(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        if !self.is_text_layer_selected(cx) {
            self.state
                .update(cx, |state, _| state.text_underline = !state.text_underline);
            cx.notify();
            return Ok(());
        }
        self.edit_selected_text(cx, |data| {
            data.underline = Some(!data.underline.unwrap_or(false));
        })
    }

    pub(crate) fn toggle_text_strikethrough(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if !self.is_text_layer_selected(cx) {
            self.state.update(cx, |state, _| {
                state.text_strikethrough = !state.text_strikethrough;
            });
            cx.notify();
            return Ok(());
        }
        self.edit_selected_text(cx, |data| {
            data.strikethrough = Some(!data.strikethrough.unwrap_or(false));
        })
    }

    pub(crate) fn toggle_text_uppercase(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        if !self.is_text_layer_selected(cx) {
            self.state
                .update(cx, |state, _| state.text_uppercase = !state.text_uppercase);
            cx.notify();
            return Ok(());
        }
        self.edit_selected_text(cx, |data| {
            data.uppercase = Some(!data.uppercase.unwrap_or(false));
        })
    }

    /// The layer's value in edit mode, the next-text default otherwise.
    pub(crate) fn effective_text_stroke_width(&self, cx: &Context<Self>) -> f64 {
        let state = self.state.read(cx);
        if self.is_text_layer_selected(cx) {
            state.selected_text_stroke_width
        } else {
            state.text_stroke_width
        }
    }

    /// Stroke width from the popover's slider and toggle, clamped 0..100.
    pub(crate) fn set_text_stroke_width(
        &mut self,
        value: f64,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let value = value.clamp(0.0, 100.0);
        if !self.is_text_layer_selected(cx) {
            self.state
                .update(cx, |state, _| state.text_stroke_width = value);
            cx.notify();
            return Ok(());
        }
        self.edit_selected_text(cx, |data| data.stroke.width = value)
    }

    /// The input clamps 1..100: clearing the box must not disable the stroke.
    pub(crate) fn set_text_stroke_width_field(
        &mut self,
        value: f64,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        self.set_text_stroke_width(value.clamp(1.0, 100.0), cx)
    }

    /// The stepper never disables the stroke; 1 is its floor.
    pub(crate) fn step_text_stroke(&mut self, delta: f64, cx: &mut Context<Self>) {
        let current = self.effective_text_stroke_width(cx);
        let _ = self.set_text_stroke_width((current + delta).clamp(1.0, 100.0), cx);
        cx.notify();
    }

    pub(crate) fn toggle_text_stroke(&mut self, cx: &mut Context<Self>) {
        let next = if self.effective_text_stroke_width(cx) > 0.0 {
            0.0
        } else {
            4.0
        };
        let _ = self.set_text_stroke_width(next, cx);
        cx.notify();
    }

    pub(crate) fn set_text_stroke_color(&mut self, color: [u8; 4], cx: &mut Context<Self>) {
        let hex = crate::palette::to_hex(color);
        if !self.is_text_layer_selected(cx) {
            self.state
                .update(cx, |state, _| state.text_stroke_color = color);
            cx.notify();
            return;
        }
        if let Err(error) = self.edit_selected_text(cx, |data| data.stroke.color = hex) {
            self.set_status_error(Some(format!("Text: {error}")), cx);
        }
    }

    pub(crate) fn set_text_stroke_align(
        &mut self,
        align: photrez_core::document::layer_params::TextStrokeAlign,
        cx: &mut Context<Self>,
    ) {
        if !self.is_text_layer_selected(cx) {
            self.state
                .update(cx, |state, _| state.text_stroke_align = align);
            cx.notify();
            return;
        }
        if let Err(error) = self.edit_selected_text(cx, |data| data.stroke.align = Some(align)) {
            self.set_status_error(Some(format!("Text: {error}")), cx);
        }
    }

    /// The text stroke pill toggles the popover, not the outline.
    pub(crate) fn toggle_text_stroke_popover(
        &mut self,
        window: &mut gpui_kit::Window,
        cx: &mut Context<Self>,
    ) {
        self.toggle_popover(Popover::TextStroke, window, cx);
    }

    pub(crate) fn close_text_stroke_popover(&mut self, cx: &mut Context<Self>) {
        self.close_popover(Popover::TextStroke, cx);
    }
}

fn set_shape_fill_color_params(params: &mut ShapeParams, hex: String) {
    params.fill.color = hex;
    params.fill.kind = ShapeFillKind::Solid;
    params.fill.gradient = None;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stored_gradient() -> ShapeGradient {
        ShapeGradient {
            kind: ShapeGradientKind::Linear,
            start: [2.0, 3.0],
            end: [40.0, 40.0],
            radius: 20.0,
            stops: vec![
                ShapeGradientStop {
                    position: 0.0,
                    color: "#FF0000".to_owned(),
                },
                ShapeGradientStop {
                    position: 0.25,
                    color: "#00FF00".to_owned(),
                },
                ShapeGradientStop {
                    position: 1.0,
                    color: "#0000FF".to_owned(),
                },
            ],
        }
    }

    /// A solid fill colour clears any stored gradient.
    #[test]
    fn solid_fill_color_clears_stored_gradient() {
        let mut params = ShapeParams::default();
        params.fill.kind = ShapeFillKind::Gradient;
        params.fill.color = "#123456".to_owned();
        params.fill.gradient = Some(stored_gradient());

        set_shape_fill_color_params(&mut params, "#ABCDEF".to_owned());

        assert_eq!(params.fill.color, "#ABCDEF");
        assert_eq!(params.fill.kind, ShapeFillKind::Solid);
        assert!(params.fill.gradient.is_none());
    }

    #[test]
    fn type_change_keeps_every_stored_stop_and_position() {
        let state = crate::state::AppState {
            gradient_radial: true,
            ..Default::default()
        };
        let result =
            shape_gradient_from_stored(&state, &stored_gradient(), GradientEdit::KeepStops);
        assert_eq!(result.kind, ShapeGradientKind::Radial);
        assert_eq!(result.stops, stored_gradient().stops);
        assert_eq!(result.start, [2.0, 3.0]);
        assert_eq!(result.end, [40.0, 40.0]);
        assert_eq!(result.radius, 20.0);
    }

    /// A committed radial gradient must have a positive radius.
    #[test]
    fn radial_type_switch_from_zero_radius_gets_a_positive_radius() {
        let mut stored = stored_gradient();
        stored.radius = 0.0;
        let state = crate::state::AppState {
            gradient_radial: true,
            ..Default::default()
        };
        let result =
            shape_gradient_for_edit(&state, 40.0, 40.0, Some(&stored), GradientEdit::KeepStops);
        assert_eq!(result.kind, ShapeGradientKind::Radial);
        assert!(
            result.radius > 0.0,
            "a committed radial gradient must have a positive radius"
        );
        assert_eq!(
            result.radius,
            (stored.end[0] - stored.start[0]).hypot(stored.end[1] - stored.start[1])
        );
    }

    #[test]
    fn reverse_mirrors_stored_stops_and_positions() {
        let state = crate::state::AppState::default();
        let result = shape_gradient_from_stored(&state, &stored_gradient(), GradientEdit::Reverse);
        assert_eq!(
            result.stops,
            vec![
                ShapeGradientStop {
                    position: 0.0,
                    color: "#0000FF".to_owned(),
                },
                ShapeGradientStop {
                    position: 0.75,
                    color: "#00FF00".to_owned(),
                },
                ShapeGradientStop {
                    position: 1.0,
                    color: "#FF0000".to_owned(),
                },
            ]
        );
        assert_eq!(result.start, [2.0, 3.0]);
        assert_eq!(result.end, [40.0, 40.0]);
    }

    #[test]
    fn reverse_keeps_stored_kind() {
        let state = crate::state::AppState {
            gradient_radial: true,
            ..Default::default()
        };
        let result = shape_gradient_from_stored(&state, &stored_gradient(), GradientEdit::Reverse);
        assert_eq!(result.kind, ShapeGradientKind::Linear);
    }

    #[test]
    fn selecting_existing_gradient_keeps_stored_kind() {
        let state = crate::state::AppState {
            gradient_radial: true,
            ..Default::default()
        };
        let result =
            shape_gradient_from_stored(&state, &stored_gradient(), GradientEdit::SelectMode);
        assert_eq!(result.kind, ShapeGradientKind::Linear);
        assert_eq!(result.stops, stored_gradient().stops);
    }

    #[test]
    fn paint_constructor_still_builds_two_stops_for_a_new_gradient() {
        let state = crate::state::AppState {
            fg_color: [255, 0, 0, 255],
            bg_color: [0, 0, 255, 255],
            ..Default::default()
        };
        let gradient = shape_gradient_from_paint(&state, 40.0, 40.0, None);
        assert_eq!(gradient.stops.len(), 2);
        assert_eq!(gradient.stops[0].color, "#FF0000");
        assert_eq!(gradient.stops[1].color, "#0000FF");
        assert_eq!(gradient.end, [40.0, 40.0]);
        assert_eq!(gradient.radius, 20.0);
    }

    #[test]
    fn fg_transparent_keeps_the_foreground_first_and_fades_the_second() {
        let state = crate::state::AppState {
            fg_color: [10, 20, 30, 255],
            bg_color: [200, 210, 220, 255],
            gradient_fg_transparent: true,
            ..Default::default()
        };
        let gradient = shape_gradient_from_paint(&state, 40.0, 40.0, None);
        assert_eq!(gradient.stops[0].color, "#0A141E");
        assert_eq!(gradient.stops[1].color, "#0a141e00");
    }

    #[test]
    fn ordinary_gradient_keeps_the_fg_bg_pair() {
        let state = crate::state::AppState {
            fg_color: [10, 20, 30, 255],
            bg_color: [200, 210, 220, 255],
            ..Default::default()
        };
        let gradient = shape_gradient_from_paint(&state, 40.0, 40.0, None);
        assert_eq!(gradient.stops[0].color, "#0A141E");
        assert_eq!(gradient.stops[1].color, "#C8D2DC");
    }

    #[test]
    fn preset_keeps_the_stored_gradient_kind() {
        let mut existing = stored_gradient();
        existing.kind = ShapeGradientKind::Radial;
        let state = crate::state::AppState::default();
        let result =
            shape_gradient_for_edit(&state, 40.0, 40.0, Some(&existing), GradientEdit::Paint);
        assert_eq!(result.kind, ShapeGradientKind::Radial);
        assert_eq!(result.stops.len(), 2);
        assert_eq!(result.start, existing.start);
    }

    #[test]
    fn preset_without_stored_gradient_uses_paint_flags() {
        let state = crate::state::AppState {
            gradient_radial: true,
            ..Default::default()
        };
        let result = shape_gradient_for_edit(&state, 40.0, 40.0, None, GradientEdit::Paint);
        assert_eq!(result.kind, ShapeGradientKind::Radial);
        assert_eq!(result.radius, 40.0 * 2.0_f64.sqrt());
    }

    /// A radial gradient reaches its last stop at the `end` endpoint.
    #[test]
    fn radial_paint_radius_reaches_the_end_endpoint() {
        let state = crate::state::AppState {
            gradient_radial: true,
            ..Default::default()
        };
        let gradient = shape_gradient_from_paint(&state, 30.0, 40.0, None);
        assert_eq!(gradient.radius, 50.0);
    }
}
