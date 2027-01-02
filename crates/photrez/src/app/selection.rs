//! Pixel selection commands and the app-local selection clipboard: actions go
//! through core commands and the pixel store, never a second document state.
//! The clipboard is an in-memory image buffer, not the OS clipboard.

use gpui_kit::{AppContext, Context};
use photrez_core::document::content::{
    BasicAdjustment, BlendMode, LayerMaskMeta, LayerType, PtzLayer, SelectionShape, SelectionState,
    ShapeParams, TextData, Transform2D,
};
use photrez_core::protocol::Command;

use super::App;
use super::transform_geometry::{
    document_to_layer_local, layer_aabb, layer_frame_size, layer_local_to_document,
    rotated_rect_corners,
};

#[derive(Clone, Debug)]
pub(crate) struct ClipboardImage {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

/// Snapshot of one layer copied into the in-app clipboard with owned pixels to avoid cross-doc StateNode aliasing.
#[derive(Clone, Debug)]
pub(crate) struct CopiedLayer {
    pub name: String,
    pub layer_type: LayerType,
    pub width: f64,
    pub height: f64,
    pub frame_size: (f64, f64),
    pub transform: Transform2D,
    pub opacity: f64,
    pub blend_mode: BlendMode,
    pub visible: bool,
    pub locked: bool,
    pub is_background: bool,
    pub lock_transparency: Option<bool>,
    pub lock_position: Option<bool>,
    pub lock_rotation: Option<bool>,
    pub basic_adjustment: Option<BasicAdjustment>,
    pub shape_params: Option<ShapeParams>,
    pub text_data: Option<TextData>,
    pub pixels: Option<ClipboardImage>,
    pub mask: Option<LayerMaskMeta>,
    pub mask_grid: Option<photrez_core::raster::mask::MaskGrid>,
    pub clipping_mask: Option<bool>,
}

#[derive(Clone, Debug)]
pub(crate) enum AppClipboard {
    SelectionPixels(ClipboardImage),
    Layers(Vec<CopiedLayer>),
}

struct SelectionTarget<'a> {
    doc_id: String,
    layer: PtzLayer,
    canonical: &'a photrez_core::raster::layer::PixelLayer,
    mask: SelectionMask,
}

/// Exact document-space membership of one selection, tested per layer-local pixel.
#[derive(Clone, Debug)]
pub(crate) struct SelectionCoverage {
    transform: Transform2D,
    layer_width: f64,
    layer_height: f64,
    centre_x: f64,
    centre_y: f64,
    half_width: f64,
    half_height: f64,
    cos: f64,
    sin: f64,
    ellipse: bool,
    inverted: bool,
}

impl SelectionCoverage {
    pub(crate) fn new(
        transform: &Transform2D,
        layer_width: f64,
        layer_height: f64,
        selection: &SelectionState,
    ) -> Self {
        let (sin, cos) = selection.angle.to_radians().sin_cos();
        Self {
            transform: transform.clone(),
            layer_width,
            layer_height,
            centre_x: selection.x + selection.width / 2.0,
            centre_y: selection.y + selection.height / 2.0,
            half_width: selection.width / 2.0,
            half_height: selection.height / 2.0,
            cos,
            sin,
            ellipse: matches!(selection.shape, Some(SelectionShape::Ellipse)),
            inverted: selection.inverted.unwrap_or(false),
        }
    }

    pub(crate) fn inverted(&self) -> bool {
        self.inverted
    }

    pub(crate) fn ellipse(&self) -> bool {
        self.ellipse
    }

    pub(crate) fn covers(&self, px: i32, py: i32) -> bool {
        let document = layer_local_to_document(
            f64::from(px) + 0.5,
            f64::from(py) + 0.5,
            &self.transform,
            self.layer_width,
            self.layer_height,
        );
        let dx = document.x - self.centre_x;
        let dy = document.y - self.centre_y;
        // Undo the selection rotation, then measure from its top-left corner.
        let u = dx * self.cos + dy * self.sin + self.half_width;
        let v = -dx * self.sin + dy * self.cos + self.half_height;
        let inside = if self.ellipse {
            self.half_width > 0.0 && self.half_height > 0.0 && {
                let nx = (u - self.half_width) / self.half_width;
                let ny = (v - self.half_height) / self.half_height;
                nx * nx + ny * ny <= 1.0
            }
        } else {
            u >= 0.0 && u < self.half_width * 2.0 && v >= 0.0 && v < self.half_height * 2.0
        };
        inside != self.inverted
    }
}

#[derive(Debug)]
struct SelectionMask {
    x0: u32,
    y0: u32,
    x1: u32,
    y1: u32,
    coverage: SelectionCoverage,
}

impl SelectionMask {
    /// Pixels the command iterates: the layer box for an inverted selection,
    /// the mask box otherwise.
    fn window(&self, layer_w: u32, layer_h: u32) -> (u32, u32, u32, u32) {
        if self.coverage.inverted() {
            (0, 0, layer_w, layer_h)
        } else {
            (self.x0, self.y0, self.x1, self.y1)
        }
    }

    fn covers(&self, px: u32, py: u32) -> bool {
        let (Ok(px), Ok(py)) = (i32::try_from(px), i32::try_from(py)) else {
            return false;
        };
        self.coverage.covers(px, py)
    }
}

#[derive(Clone, PartialEq, Debug, Default, gpui_kit::Action)]
#[action(namespace = photrez, no_json)]
pub(crate) struct SelectAllAction;

#[derive(Clone, PartialEq, Debug, Default, gpui_kit::Action)]
#[action(namespace = photrez, no_json)]
pub(crate) struct DeselectAction;

#[derive(Clone, PartialEq, Debug, Default, gpui_kit::Action)]
#[action(namespace = photrez, no_json)]
pub(crate) struct InvertSelectionAction;

#[derive(Clone, PartialEq, Debug, Default, gpui_kit::Action)]
#[action(namespace = photrez, no_json)]
pub(crate) struct ToggleSelectionEditModeAction;

#[derive(Clone, PartialEq, Debug, Default, gpui_kit::Action)]
#[action(namespace = photrez, no_json)]
pub(crate) struct CopySelectionAction;

#[derive(Clone, PartialEq, Debug, Default, gpui_kit::Action)]
#[action(namespace = photrez, no_json)]
pub(crate) struct CutSelectionAction;

#[derive(Clone, PartialEq, Debug, Default, gpui_kit::Action)]
#[action(namespace = photrez, no_json)]
pub(crate) struct PasteSelectionAction;

#[derive(Clone, PartialEq, Debug, Default, gpui_kit::Action)]
#[action(namespace = photrez, no_json)]
pub(crate) struct DeleteSelectionAction;

impl App {
    pub(crate) fn select_all_action(&mut self, _: &SelectAllAction, cx: &mut Context<Self>) {
        let result = self.select_all(cx);
        self.run_selection_action(result, cx);
    }

    pub(crate) fn deselect_action(&mut self, _: &DeselectAction, cx: &mut Context<Self>) {
        if !self.pixel_selection_present()
            && self.state.read(cx).active_tool == crate::state::ToolId::Move
        {
            self.deselect_all_layers(cx);
            return;
        }
        let result = self.deselect(cx);
        self.run_selection_action(result, cx);
    }

    pub(crate) fn invert_selection_action(
        &mut self,
        _: &InvertSelectionAction,
        cx: &mut Context<Self>,
    ) {
        let result = self.invert_selection(cx);
        self.run_selection_action(result, cx);
    }

    /// Ctrl+T: toggle selection transform handles in Selection tool, or switch to Move with transform controls.
    pub(crate) fn toggle_selection_edit_mode_action(
        &mut self,
        _: &ToggleSelectionEditModeAction,
        cx: &mut Context<Self>,
    ) {
        if self.state.read(cx).active_tool == crate::state::ToolId::Selection
            && self.pixel_selection_present()
        {
            if self
                .committed_selection()
                .is_some_and(|selection| selection.inverted == Some(true))
            {
                self.selection_edit_mode = false;
                cx.notify();
                return;
            }
            self.selection_edit_mode = !self.selection_edit_mode;
            cx.notify();
            return;
        }
        if self.active_document.is_none() {
            return;
        }
        self.select_canvas_tool(crate::state::ToolId::Move, cx);
        self.state
            .update(cx, |state, _| state.show_transform_controls = true);
        cx.notify();
    }

    /// Cut/copy need a selection plus a bitmap layer or multi-selection.
    pub(crate) fn copy_cut_enabled(&self, cx: &Context<Self>) -> bool {
        if !self.pixel_selection_present() {
            return false;
        }
        self.selected_core_ids(cx).len() > 1 || self.active_layer_has_bitmap(cx)
    }

    /// Copy is enabled for a copyable pixel selection or any selected layer when no selection exists.
    pub(crate) fn copy_enabled(&self, cx: &Context<Self>) -> bool {
        if self.pixel_selection_present() {
            self.copy_cut_enabled(cx)
        } else {
            !self.selected_core_ids(cx).is_empty()
        }
    }

    /// Cut is enabled for a copyable pixel selection or at least one deletable selected layer.
    pub(crate) fn cut_enabled(&self, cx: &Context<Self>) -> bool {
        if self.pixel_selection_present() {
            self.copy_cut_enabled(cx)
        } else {
            self.cuttable_selected_layer_ids(cx)
                .is_ok_and(|ids| !ids.is_empty())
        }
    }

    pub(crate) fn copy_selection_action(
        &mut self,
        _: &CopySelectionAction,
        cx: &mut Context<Self>,
    ) {
        let result = if self.pixel_selection_present() {
            if !self.copy_cut_enabled(cx) {
                return;
            }
            self.copy_selection(cx)
        } else {
            if !self.copy_enabled(cx) {
                return;
            }
            self.copy_selected_layers(cx)
        };
        self.run_selection_action(result, cx);
    }

    pub(crate) fn copy_selected_layers_action(&mut self, cx: &mut Context<Self>) {
        if self.selected_core_ids(cx).is_empty() {
            return;
        }
        let result = self.copy_selected_layers(cx);
        self.run_selection_action(result, cx);
    }

    pub(crate) fn cut_selection_action(&mut self, _: &CutSelectionAction, cx: &mut Context<Self>) {
        if self.transform_drag.is_some() || self.group_transform_drag.is_some() {
            return;
        }
        let result = if self.pixel_selection_present() {
            if !self.copy_cut_enabled(cx) {
                return;
            }
            self.cut_selection(cx)
        } else {
            if self.selected_core_ids(cx).is_empty() {
                return;
            }
            self.cut_selected_layers(cx)
        };
        self.run_selection_action(result, cx);
    }

    pub(crate) fn paste_selection_action(
        &mut self,
        _: &PasteSelectionAction,
        cx: &mut Context<Self>,
    ) {
        if !self.selection_clipboard_present() {
            return;
        }
        let result = self.paste_selection(cx);
        self.run_selection_action(result, cx);
    }

    pub(crate) fn delete_selection_action(
        &mut self,
        _: &DeleteSelectionAction,
        cx: &mut Context<Self>,
    ) {
        // A live transform owns the layer until pointer-up. A pixel delete
        // here would race the commit and act on geometry the user cannot see.
        if self.transform_drag.is_some() || self.group_transform_drag.is_some() {
            return;
        }
        // An open field owns Backspace: let its key listener edit the buffer.
        if self.shortcut_input_blocked(cx) {
            cx.propagate();
            return;
        }
        if self.state.read(cx).active_tool == crate::state::ToolId::Crop {
            return;
        }
        // Delete means the pixel selection, else the selected layer, else nothing.
        if self.pixel_selection_present() {
            let result = self.delete_selection(cx);
            self.run_selection_action(result, cx);
            return;
        }
        if self.selected_core_ids(cx).is_empty() {
            return;
        }
        self.delete_selected_layer(cx);
    }

    fn run_selection_action(&mut self, result: Result<(), String>, cx: &mut Context<Self>) {
        match result {
            Ok(()) => self.set_status_error(None, cx),
            Err(error) => self.show_action_error(error, cx),
        }
        cx.notify();
    }

    pub(crate) fn select_all(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        self.apply_selection_command(Command::SelectAll, cx)
    }

    pub(crate) fn deselect(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        self.selection_edit_mode = false;
        self.apply_selection_command(Command::ClearSelection, cx)
    }

    pub(crate) fn invert_selection(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        self.selection_edit_mode = false;
        self.apply_selection_command(Command::InvertSelection, cx)
    }

    pub(crate) fn apply_selection_command(
        &mut self,
        command: Command,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let doc_id = self.active_doc_id()?;
        self.sessions
            .get_mut(&doc_id)
            .ok_or_else(|| "active session is missing".to_string())?
            .loaded_document_mut()
            .document
            .apply_command((command, None))
            .map_err(|error| error.to_string())?;
        if self.input.active_brush().is_some() {
            self.refresh_brush_preview_for_selection_change(cx);
        }
        cx.notify();
        Ok(())
    }

    fn selection_state(&self) -> Result<(String, SelectionState), String> {
        let (doc_id, loaded) = self.active_loaded()?;
        let content = loaded.content_snapshot();
        let selection = content
            .selection
            .cloned()
            .ok_or_else(|| "there is no active selection".to_string())?;
        Ok((doc_id, selection))
    }

    fn selection_target(
        &mut self,
        allow_locked: bool,
        cx: &mut Context<Self>,
    ) -> Result<SelectionTarget<'_>, String> {
        let (doc_id, selection) = self.selection_state()?;
        let (_, layer) = self.selected_paint_layer(allow_locked, cx)?;
        let canonical = self
            .sessions
            .get(&doc_id)
            .and_then(|session| session.loaded_document().document.get_layer(&layer.id))
            .ok_or_else(|| "the selected layer has no pixel store".to_string())?;
        let mask = Self::selection_mask(
            &layer.transform,
            layer.width,
            layer.height,
            canonical.width,
            canonical.height,
            &selection,
        )?;
        Ok(SelectionTarget {
            doc_id,
            layer,
            canonical,
            mask,
        })
    }

    /// Arrow-key translation of the committed selection, one `SetSelection` per step.
    pub(crate) fn nudge_selection(
        &mut self,
        dx: f64,
        dy: f64,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let Some(selection) = self.committed_selection() else {
            return Ok(());
        };
        let next = SelectionState {
            x: selection.x + dx,
            y: selection.y + dy,
            ..selection
        };
        self.apply_selection_command(Command::SetSelection { selection: next }, cx)
    }

    /// The selection bar's X/Y/W/H/R fields submit one `SetSelection` that
    /// replaces one dimension; width and height ignore non-positive input, and
    /// the result takes the tool's current marquee shape.
    pub(crate) fn set_selection_field(
        &mut self,
        id: &'static str,
        value: f64,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let (_, selection) = self.selection_state()?;
        if !value.is_finite() {
            return Ok(());
        }
        let shape = match self.state.read(cx).selection_shape {
            crate::state::SelectionShape::Rect => SelectionShape::Rect,
            crate::state::SelectionShape::Ellipse => SelectionShape::Ellipse,
        };
        let (x, y, width, height) = match id {
            "sel-x" => (value, selection.y, selection.width, selection.height),
            "sel-y" => (selection.x, value, selection.width, selection.height),
            "sel-w" => {
                if value <= 0.0 {
                    return Ok(());
                }
                (selection.x, selection.y, value, selection.height)
            }
            "sel-h" => {
                if value <= 0.0 {
                    return Ok(());
                }
                (selection.x, selection.y, selection.width, value)
            }
            "sel-r" => (selection.x, selection.y, selection.width, selection.height),
            _ => return Ok(()),
        };
        let angle = if id == "sel-r" {
            value
        } else {
            selection.angle
        };
        let next = SelectionState {
            x,
            y,
            width,
            height,
            angle,
            shape: selection.shape.or(Some(shape)),
            inverted: selection.inverted,
        };
        self.apply_selection_command(Command::SetSelection { selection: next }, cx)
    }

    #[cfg(test)]
    pub(crate) fn selection_rotation_preview_for_test(&self) -> Option<f64> {
        self.selection_rotation_drag
            .as_ref()
            .map(|drag| drag.preview_angle)
    }

    #[cfg(test)]
    pub(crate) fn core_selection_for_test(&self) -> Option<SelectionState> {
        self.committed_selection()
    }

    #[cfg(test)]
    pub(crate) fn selection_edit_mode_for_test(&self) -> bool {
        self.selection_edit_mode
    }

    /// Resolve the document selection onto the layer grid: iterate the mapped box, test exactly.
    fn selection_mask(
        transform: &Transform2D,
        layer_w: f64,
        layer_h: f64,
        width: u32,
        height: u32,
        selection: &SelectionState,
    ) -> Result<SelectionMask, String> {
        let doc_w = width.max(1) as f64;
        let doc_h = height.max(1) as f64;
        let mut min_x = f64::INFINITY;
        let mut min_y = f64::INFINITY;
        let mut max_x = f64::NEG_INFINITY;
        let mut max_y = f64::NEG_INFINITY;
        let corners = rotated_rect_corners(
            selection.x,
            selection.y,
            selection.width,
            selection.height,
            selection.angle,
        );
        for corner in corners {
            let local = document_to_layer_local(corner.x, corner.y, transform, layer_w, layer_h);
            min_x = min_x.min(local.x);
            min_y = min_y.min(local.y);
            max_x = max_x.max(local.x);
            max_y = max_y.max(local.y);
        }
        if !(min_x.is_finite() && min_y.is_finite() && max_x.is_finite() && max_y.is_finite())
            || max_x <= 0.0
            || max_y <= 0.0
            || min_x >= doc_w
            || min_y >= doc_h
        {
            if selection.inverted == Some(true) {
                return Ok(SelectionMask {
                    x0: 0,
                    y0: 0,
                    x1: width.max(1),
                    y1: height.max(1),
                    coverage: SelectionCoverage::new(transform, layer_w, layer_h, selection),
                });
            }
            return Err("the selection is empty".to_string());
        }
        let x0 = min_x.floor().clamp(0.0, doc_w - 1.0) as u32;
        let y0 = min_y.floor().clamp(0.0, doc_h - 1.0) as u32;
        let x1 = max_x.ceil().clamp(1.0, doc_w) as u32;
        let y1 = max_y.ceil().clamp(1.0, doc_h) as u32;
        if x1 <= x0 || y1 <= y0 {
            return Err("the selection is empty".to_string());
        }
        Ok(SelectionMask {
            x0,
            y0,
            x1,
            y1,
            coverage: SelectionCoverage::new(transform, layer_w, layer_h, selection),
        })
    }

    pub(crate) fn copy_selection(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        let selected_ids = self.selected_core_ids(cx);
        if selected_ids.len() > 1 {
            return self.copy_multi_selection(&selected_ids, cx);
        }
        let SelectionTarget {
            canonical, mask, ..
        } = self.selection_target(true, cx)?;
        let doc_w = canonical.width as usize;
        let doc_h = canonical.height as usize;
        let (x0, y0, x1, y1) = mask.window(canonical.width, canonical.height);
        let crop_w = (x1 - x0) as usize;
        let crop_h = (y1 - y0) as usize;
        // Only the mask window is read; an inverted selection's window is the
        // whole layer, so it still reads everything it needs.
        let window = canonical.read_region(x0, y0, x1 - x0, y1 - y0);
        let mut crop = vec![0u8; crop_w * crop_h * 4];
        let any = photrez_core::raster::parallel::map_row_bands(
            &mut crop,
            crop_w * 4,
            |first_row, band| {
                let mut any = false;
                for (row, row_data) in band.chunks_mut(crop_w * 4).enumerate() {
                    let dy = y0 as usize + first_row + row;
                    if dy >= doc_h {
                        continue;
                    }
                    for col in 0..crop_w {
                        let dx = x0 as usize + col;
                        if dx >= doc_w || !mask.covers(dx as u32, dy as u32) {
                            continue;
                        }
                        let at = col * 4;
                        row_data[at..at + 4]
                            .copy_from_slice(&window[(first_row + row) * crop_w * 4 + at..][..4]);
                        if window[(first_row + row) * crop_w * 4 + at + 3] != 0 {
                            any = true;
                        }
                    }
                }
                any
            },
        );
        let any = any.into_iter().any(|any| any);
        if !any {
            return Err("the selection contains no pixels".to_string());
        }
        // Only a plain marquee copy trims transparent edges; an inverted copy is
        // the layer minus the marquee, an ellipse copy keeps its box for the paste.
        let (clip_w, clip_h, pixels) = if mask.coverage.inverted() || mask.coverage.ellipse() {
            (crop_w as u32, crop_h as u32, crop)
        } else {
            trim_transparent(crop_w, crop_h, &crop)
        };
        self.clipboard = Some(AppClipboard::SelectionPixels(ClipboardImage {
            width: clip_w,
            height: clip_h,
            pixels,
        }));
        Ok(())
    }

    fn copy_multi_selection(
        &mut self,
        selected_ids: &[String],
        _cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let (doc_id, selection) = self.selection_state()?;
        let content = self
            .sessions
            .get(&doc_id)
            .ok_or_else(|| "active session is missing".to_string())?
            .loaded_document()
            .content_snapshot()
            .to_ptz_content();
        let mut selected_layers: Vec<photrez_core::document::content::PtzLayer> = content
            .layers
            .iter()
            .filter(|layer| selected_ids.contains(&layer.id))
            .cloned()
            .collect();
        if selected_layers.is_empty() {
            return Err("no selected layers to copy".to_string());
        }
        let mut comp_content = content;
        let mut comp_selection = selection;
        if comp_selection.inverted != Some(true) {
            let corners = rotated_rect_corners(
                comp_selection.x,
                comp_selection.y,
                comp_selection.width,
                comp_selection.height,
                comp_selection.angle,
            );
            let mut min_x = f64::INFINITY;
            let mut min_y = f64::INFINITY;
            let mut max_x = f64::NEG_INFINITY;
            let mut max_y = f64::NEG_INFINITY;
            for corner in corners {
                min_x = min_x.min(corner.x);
                min_y = min_y.min(corner.y);
                max_x = max_x.max(corner.x);
                max_y = max_y.max(corner.y);
            }
            if min_x.is_finite()
                && min_y.is_finite()
                && max_x.is_finite()
                && max_y.is_finite()
                && (min_x < 0.0
                    || min_y < 0.0
                    || max_x > comp_content.width
                    || max_y > comp_content.height)
            {
                let offset_x = min_x.floor();
                let offset_y = min_y.floor();
                let box_w = (max_x.ceil() - offset_x).clamp(1.0, 16_384.0);
                let box_h = (max_y.ceil() - offset_y).clamp(1.0, 16_384.0);
                for layer in &mut selected_layers {
                    layer.transform.x -= offset_x;
                    layer.transform.y -= offset_y;
                }
                comp_selection.x -= offset_x;
                comp_selection.y -= offset_y;
                comp_content.width = box_w;
                comp_content.height = box_h;
            }
        }
        let composite = self.composite_layers(&doc_id, &comp_content, selected_layers)?;
        let identity = photrez_core::document::content::Transform2D {
            x: 0.0,
            y: 0.0,
            scale_x: 1.0,
            scale_y: 1.0,
            rotation: 0.0,
            flip_h: false,
            flip_v: false,
        };
        let mask = Self::selection_mask(
            &identity,
            f64::from(composite.width),
            f64::from(composite.height),
            composite.width,
            composite.height,
            &comp_selection,
        )?;
        let comp_w = composite.width as usize;
        let comp_h = composite.height as usize;
        let (x0, y0, x1, y1) = mask.window(composite.width, composite.height);
        let crop_w = (x1 - x0) as usize;
        let crop_h = (y1 - y0) as usize;
        let mut crop = vec![0u8; crop_w * crop_h * 4];
        let any = photrez_core::raster::parallel::map_row_bands(
            &mut crop,
            crop_w * 4,
            |first_row, band| {
                let mut any = false;
                for (row, row_data) in band.chunks_mut(crop_w * 4).enumerate() {
                    let dy = y0 as usize + first_row + row;
                    if dy >= comp_h {
                        continue;
                    }
                    for col in 0..crop_w {
                        let dx = x0 as usize + col;
                        if dx >= comp_w || !mask.covers(dx as u32, dy as u32) {
                            continue;
                        }
                        let src = (dy * comp_w + dx) * 4;
                        let dst = col * 4;
                        row_data[dst..dst + 4].copy_from_slice(&composite.pixels[src..src + 4]);
                        if composite.pixels[src + 3] != 0 {
                            any = true;
                        }
                    }
                }
                any
            },
        );
        if !any.into_iter().any(|hit| hit) {
            return Err("the selection contains no pixels".to_string());
        }
        let (clip_w, clip_h, pixels) = if mask.coverage.inverted() || mask.coverage.ellipse() {
            (crop_w as u32, crop_h as u32, crop)
        } else {
            trim_transparent(crop_w, crop_h, &crop)
        };
        self.clipboard = Some(AppClipboard::SelectionPixels(ClipboardImage {
            width: clip_w,
            height: clip_h,
            pixels,
        }));
        Ok(())
    }

    /// Cut the selected pixels: copy, then clear them in one history entry.
    pub(crate) fn cut_selection(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        self.copy_selection(cx)?;
        self.clear_selection_pixels(true, cx)
    }

    /// Delete the selected pixels in one history entry.
    pub(crate) fn delete_selection(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        self.clear_selection_pixels(false, cx)
    }

    fn clear_selection_pixels(&mut self, cut: bool, cx: &mut Context<Self>) -> Result<(), String> {
        let selected_ids = self.selected_core_ids(cx);
        if selected_ids.len() > 1 {
            return self.clear_multi_selection_pixels(cut, &selected_ids, cx);
        }
        // Read the fill colour and selection identity before the target borrow.
        let background = self.state.read(cx).bg_color;
        let selection = self
            .active_document
            .as_ref()
            .and_then(|active| self.sessions.get(&active.doc_id))
            .and_then(|session| {
                session
                    .loaded_document()
                    .content_snapshot()
                    .selection
                    .cloned()
            });
        let SelectionTarget {
            doc_id,
            layer,
            canonical,
            mask,
        } = self.selection_target(false, cx)?;
        if layer.lock_transparency == Some(true) {
            return Err(crate::i18n::t("status.toolTips.transparencyProtected"));
        }
        // The Background has no transparency to cut: deleting fills the swatch.
        let replacement = if layer.is_background == Some(true) {
            [background[0], background[1], background[2], 255]
        } else {
            [0, 0, 0, 0]
        };
        let (x0, y0, x1, y1) = mask.window(canonical.width, canonical.height);
        let region_w = (x1 - x0) as usize;
        let region_h = (y1 - y0) as usize;
        let label = if cut { "Cut" } else { "Delete Selection" };
        if u64::from(canonical.width) * u64::from(canonical.height)
            >= super::heavy_ops::HEAVY_PIXELS
        {
            // The guard is the layer state plus the selection, never the whole document version.
            let snapshot = super::heavy_ops::PaintSnapshot {
                doc_id,
                layer_id: layer.id.clone(),
                state: canonical.current_state(),
                width: canonical.width,
                height: canonical.height,
                transform: layer.transform.clone(),
                lock_transparency: false,
                selection: super::heavy_ops::selection_fingerprint(selection.as_ref()),
            };
            self.spawn_paint(
                snapshot,
                label,
                move |snapshot, base| {
                    let width = snapshot.width as usize;
                    let mut filled = base.to_vec();
                    let mut changed = false;
                    for row in 0..region_h {
                        let gy = y0 + row as u32;
                        for col in 0..region_w {
                            let gx = x0 + col as u32;
                            if !mask.covers(gx, gy) {
                                continue;
                            }
                            let index = (gy as usize * width + gx as usize) * 4;
                            if filled[index..index + 4] != replacement {
                                filled[index..index + 4].copy_from_slice(&replacement);
                                changed = true;
                            }
                        }
                    }
                    changed.then_some(filled)
                },
                cx,
            );
            return Ok(());
        }
        let mut pixels = canonical.read_region(x0, y0, x1 - x0, y1 - y0);
        let changed = photrez_core::raster::parallel::map_row_bands(
            &mut pixels,
            region_w * 4,
            |first_row, band| {
                let mut changed = false;
                for (row, row_data) in band.chunks_mut(region_w * 4).enumerate() {
                    let gy = y0 + (first_row + row) as u32;
                    for col in 0..region_w {
                        let gx = x0 + col as u32;
                        if !mask.covers(gx, gy) {
                            continue;
                        }
                        let index = col * 4;
                        if row_data[index..index + 4] != replacement {
                            row_data[index..index + 4].copy_from_slice(&replacement);
                            changed = true;
                        }
                    }
                }
                changed
            },
        );
        let changed = changed.into_iter().any(|changed| changed);
        if !changed {
            return Err("the selection contains no opaque pixels".to_string());
        }
        let written = self
            .sessions
            .get_mut(&doc_id)
            .ok_or_else(|| "active session is missing".to_string())?
            .loaded_document_mut()
            .document
            .write_region(&layer.id, x0 as i64, y0 as i64, region_w, region_h, pixels)
            .ok_or_else(|| "pixel region write was refused".to_string())?;
        let _ = written;
        self.sessions
            .mark_history_dirty(&doc_id)
            .map_err(|error| format!("dirty state failed: {error:?}"))?;
        if let Some(session) = self.sessions.get_mut(&doc_id) {
            session
                .loaded_document_mut()
                .document
                .set_history_label(if cut { "Cut" } else { "Delete Selection" });
        }
        self.refresh_after_edit(cx)?;
        self.refresh_layer_thumbs(&doc_id);
        Ok(())
    }

    fn clear_multi_selection_pixels(
        &mut self,
        cut: bool,
        selected_ids: &[String],
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let background = self.state.read(cx).bg_color;
        let (doc_id, selection) = self.selection_state()?;
        let selection_fp = super::heavy_ops::selection_fingerprint(Some(&selection));
        let label = if cut { "Cut" } else { "Delete Selection" };

        struct MultiClearTarget {
            layer_id: String,
            width: u32,
            height: u32,
            state: std::sync::Arc<photrez_core::raster::state_node::StateNode>,
            transform: photrez_core::document::content::Transform2D,
            mask: SelectionMask,
            replacement: [u8; 4],
        }

        let mut targets = Vec::new();
        let mut hidden_count = 0usize;
        let mut locked_count = 0usize;
        let mut transparency_locked_count = 0usize;
        let mut non_raster_count = 0usize;
        let mut non_intersecting_count = 0usize;

        {
            let session = self
                .sessions
                .get(&doc_id)
                .ok_or_else(|| "active session is missing".to_string())?;
            let loaded = session.loaded_document();
            let content = loaded.content_snapshot();
            for layer in content
                .layers
                .iter()
                .filter(|layer| selected_ids.contains(&layer.id))
            {
                if !layer.visible {
                    hidden_count += 1;
                    continue;
                }
                if layer.locked {
                    locked_count += 1;
                    continue;
                }
                if layer.lock_transparency == Some(true) {
                    transparency_locked_count += 1;
                    continue;
                }
                if layer.layer_type != photrez_core::document::content::LayerType::Raster {
                    non_raster_count += 1;
                    continue;
                }
                let Some(canonical) = loaded.document.get_layer(&layer.id) else {
                    non_raster_count += 1;
                    continue;
                };
                let Ok(mask) = Self::selection_mask(
                    &layer.transform,
                    layer.width,
                    layer.height,
                    canonical.width,
                    canonical.height,
                    &selection,
                ) else {
                    non_intersecting_count += 1;
                    continue;
                };
                let replacement = if layer.is_background == Some(true) {
                    [background[0], background[1], background[2], 255]
                } else {
                    [0, 0, 0, 0]
                };
                targets.push(MultiClearTarget {
                    layer_id: layer.id.clone(),
                    width: canonical.width,
                    height: canonical.height,
                    state: canonical.current_state(),
                    transform: layer.transform.clone(),
                    mask,
                    replacement,
                });
            }
        }

        if targets.is_empty() {
            if hidden_count > 0
                && locked_count == 0
                && transparency_locked_count == 0
                && non_raster_count == 0
                && non_intersecting_count == 0
            {
                return Err("selected layers are hidden".to_string());
            }
            if locked_count > 0
                && transparency_locked_count == 0
                && non_raster_count == 0
                && non_intersecting_count == 0
            {
                return Err("selected layers are locked".to_string());
            }
            if transparency_locked_count > 0 && non_raster_count == 0 && non_intersecting_count == 0
            {
                return Err(crate::i18n::t("status.toolTips.transparencyProtected"));
            }
            if non_raster_count > 0 && non_intersecting_count == 0 {
                return Err("selected layers have no editable raster pixels".to_string());
            }
            if non_intersecting_count > 0 {
                return Err("no selected layers intersect the selection".to_string());
            }
            return Err("no editable selected layers intersect the selection".to_string());
        }

        let is_heavy = targets.iter().any(|target| {
            u64::from(target.width) * u64::from(target.height) >= super::heavy_ops::HEAVY_PIXELS
        });

        let compute_writes =
            |targets: &[MultiClearTarget]| -> Vec<photrez_core::pixel::LayerRegionWrite> {
                let mut writes = Vec::new();
                for target in targets {
                    let (x0, y0, x1, y1) = target.mask.window(target.width, target.height);
                    let region_w = (x1 - x0) as usize;
                    let region_h = (y1 - y0) as usize;
                    let mut pixels = target.state.grid.read_region(x0, y0, x1 - x0, y1 - y0);
                    let changed = photrez_core::raster::parallel::map_row_bands(
                        &mut pixels,
                        region_w * 4,
                        |first_row, band| {
                            let mut changed = false;
                            for (row, row_data) in band.chunks_mut(region_w * 4).enumerate() {
                                let gy = y0 + (first_row + row) as u32;
                                for col in 0..region_w {
                                    let gx = x0 + col as u32;
                                    if !target.mask.covers(gx, gy) {
                                        continue;
                                    }
                                    let index = col * 4;
                                    if row_data[index..index + 4] != target.replacement {
                                        row_data[index..index + 4]
                                            .copy_from_slice(&target.replacement);
                                        changed = true;
                                    }
                                }
                            }
                            changed
                        },
                    );
                    if changed.into_iter().any(|hit| hit) {
                        writes.push(photrez_core::pixel::LayerRegionWrite {
                            layer_id: target.layer_id.clone(),
                            x: x0 as i64,
                            y: y0 as i64,
                            width: region_w,
                            height: region_h,
                            rgba: pixels,
                        });
                    }
                }
                writes
            };

        if is_heavy {
            let guards: Vec<(
                String,
                std::sync::Arc<photrez_core::raster::state_node::StateNode>,
                photrez_core::document::content::Transform2D,
            )> = targets
                .iter()
                .map(|t| (t.layer_id.clone(), t.state.clone(), t.transform.clone()))
                .collect();
            let generation = self.begin_heavy_op(label, cx);
            let doc_id_bg = doc_id.clone();
            cx.spawn(async move |this, cx| {
                let writes = cx
                    .background_spawn(async move { compute_writes(&targets) })
                    .await;
                let _ = this.update(cx, |app, cx| {
                    if !app.take_heavy_op(generation, cx) {
                        return;
                    }
                    if app
                        .active_document
                        .as_ref()
                        .map(|active| active.doc_id.as_str())
                        != Some(doc_id_bg.as_str())
                    {
                        return;
                    }
                    let valid = app.sessions.get(&doc_id_bg).is_some_and(|session| {
                        let loaded = session.loaded_document();
                        let content = loaded.content_snapshot();
                        if super::heavy_ops::selection_fingerprint(content.selection)
                            != selection_fp
                        {
                            return false;
                        }
                        guards
                            .iter()
                            .all(|(layer_id, expected_state, expected_transform)| {
                                let Some(layer) = content.layers.iter().find(|l| &l.id == layer_id)
                                else {
                                    return false;
                                };
                                if !layer.visible
                                    || layer.locked
                                    || layer.lock_transparency == Some(true)
                                    || &layer.transform != expected_transform
                                {
                                    return false;
                                }
                                loaded
                                    .document
                                    .get_layer(layer_id)
                                    .is_some_and(|canonical| {
                                        std::sync::Arc::ptr_eq(
                                            &canonical.current_state(),
                                            expected_state,
                                        )
                                    })
                            })
                    });
                    if !valid {
                        return;
                    }
                    if writes.is_empty() {
                        app.show_action_error(
                            "no selected layers contain pixels to clear in the selection"
                                .to_string(),
                            cx,
                        );
                        cx.notify();
                        return;
                    }
                    let Some(session) = app.sessions.get_mut(&doc_id_bg) else {
                        return;
                    };
                    if session
                        .loaded_document_mut()
                        .document
                        .write_regions_atomic(writes)
                        .is_none()
                    {
                        app.show_action_error("pixel region write was refused".to_string(), cx);
                        cx.notify();
                        return;
                    }
                    let _ = app.sessions.mark_history_dirty(&doc_id_bg);
                    if let Some(session) = app.sessions.get_mut(&doc_id_bg) {
                        session
                            .loaded_document_mut()
                            .document
                            .set_history_label(label);
                    }
                    if let Err(error) = app.refresh_after_edit(cx) {
                        app.show_action_error(error, cx);
                    }
                    app.refresh_layer_thumbs(&doc_id_bg);
                    cx.notify();
                });
            })
            .detach();
            return Ok(());
        }

        let writes = compute_writes(&targets);
        if writes.is_empty() {
            return Err("no selected layers contain pixels to clear in the selection".to_string());
        }
        self.sessions
            .get_mut(&doc_id)
            .ok_or_else(|| "active session is missing".to_string())?
            .loaded_document_mut()
            .document
            .write_regions_atomic(writes)
            .ok_or_else(|| "pixel region write was refused".to_string())?;
        self.sessions
            .mark_history_dirty(&doc_id)
            .map_err(|error| format!("dirty state failed: {error:?}"))?;
        if let Some(session) = self.sessions.get_mut(&doc_id) {
            session
                .loaded_document_mut()
                .document
                .set_history_label(label);
        }
        self.refresh_after_edit(cx)?;
        self.refresh_layer_thumbs(&doc_id);
        Ok(())
    }

    /// Copy all selected layers in stack order into the in-app clipboard without mutating the document.
    pub(crate) fn copy_selected_layers(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        let selected_ids = self.selected_core_ids(cx);
        if selected_ids.is_empty() {
            return Err(crate::i18n::t("adjustments.noLayerSelected"));
        }
        let active_text_draft = self.state.read(cx).text_edit.as_ref().and_then(|session| {
            if session.content.trim().is_empty() {
                return None;
            }
            let mut data = session.data.clone();
            data.content = session.content.clone();
            Some((session.layer_id.clone(), data, session.preview))
        });
        let (doc_id, loaded) = self.active_loaded()?;
        let _ = doc_id;
        let content = loaded.content_snapshot();
        let mut copied = Vec::with_capacity(selected_ids.len());
        for layer in content
            .layers
            .iter()
            .filter(|layer| selected_ids.contains(&layer.id))
        {
            let pixels = if matches!(layer.layer_type, LayerType::Raster) {
                let canonical = loaded
                    .document
                    .get_layer(&layer.id)
                    .ok_or_else(|| "the selected layer has no pixel store".to_string())?;
                Some(ClipboardImage {
                    width: canonical.width,
                    height: canonical.height,
                    pixels: canonical.to_row_major(),
                })
            } else {
                None
            };
            let (width, height, frame_size, text_data) =
                if matches!(layer.layer_type, LayerType::Text)
                    && let Some((_, draft_data, preview)) = active_text_draft
                        .as_ref()
                        .filter(|(draft_id, _, _)| draft_id == &layer.id)
                {
                    let (w, h) = if draft_data.box_mode
                        == photrez_core::document::layer_params::TextBoxMode::Area
                    {
                        (
                            draft_data.box_width.max(1.0),
                            draft_data.box_height.max(1.0),
                        )
                    } else if preview.0 > 0 && preview.1 > 0 {
                        (f64::from(preview.0), f64::from(preview.1))
                    } else {
                        (layer.width, layer.height)
                    };
                    (w, h, (w, h), Some(draft_data.clone()))
                } else {
                    (
                        layer.width,
                        layer.height,
                        layer_frame_size(layer),
                        layer.text_data.clone(),
                    )
                };
            copied.push(CopiedLayer {
                name: layer.name.clone(),
                layer_type: layer.layer_type.clone(),
                width,
                height,
                frame_size,
                transform: layer.transform.clone(),
                opacity: layer.opacity,
                blend_mode: layer.blend_mode.clone(),
                visible: layer.visible,
                locked: layer.locked,
                is_background: layer.is_background == Some(true),
                lock_transparency: layer.lock_transparency,
                lock_position: layer.lock_position,
                lock_rotation: layer.lock_rotation,
                basic_adjustment: layer.basic_adjustment.clone(),
                shape_params: layer.shape_params.clone(),
                text_data,
                pixels,
                mask: layer.mask.clone(),
                mask_grid: loaded
                    .document
                    .get_mask(&layer.id)
                    .map(|mask| mask.current_state().grid.clone()),
                clipping_mask: layer.clipping_mask,
            });
        }
        if copied.is_empty() {
            return Err("no selected layers to copy".to_string());
        }
        self.clipboard = Some(AppClipboard::Layers(copied));
        Ok(())
    }

    /// Return deletable (unlocked, non-Background) selected layer ids if at least one layer remains.
    pub(crate) fn cuttable_selected_layer_ids(
        &self,
        cx: &Context<Self>,
    ) -> Result<Vec<String>, String> {
        let selected_ids = self.selected_core_ids(cx);
        if selected_ids.is_empty() {
            return Err(crate::i18n::t("adjustments.noLayerSelected"));
        }
        let (_, loaded) = self.active_loaded()?;
        let content = loaded.content_snapshot();
        let total_layers = content.layers.len();
        let mut deletable = Vec::new();
        let mut background_count = 0usize;
        let mut locked_count = 0usize;
        for layer in content
            .layers
            .iter()
            .filter(|layer| selected_ids.contains(&layer.id))
        {
            if layer.is_background == Some(true) {
                background_count += 1;
                continue;
            }
            if layer.locked {
                locked_count += 1;
                continue;
            }
            deletable.push(layer.id.clone());
        }
        if deletable.is_empty() {
            if background_count > 0 && locked_count == 0 {
                return Err(crate::i18n::t("layers.cannotDeleteBackground"));
            }
            return Err("cannot cut locked layers".to_string());
        }
        if total_layers <= 1 || deletable.len() >= total_layers {
            return Err("cannot cut the last remaining layer".to_string());
        }
        Ok(deletable)
    }

    /// Copy selected layers to the clipboard and remove the deletable ones in one undo step.
    pub(crate) fn cut_selected_layers(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        let deletable = self.cuttable_selected_layer_ids(cx)?;
        self.copy_selected_layers(cx)?;
        let doc_id = self.active_doc_id()?;
        self.apply_core_command(&doc_id, Command::DeleteLayers { ids: deletable }, true, cx)?;
        if let Some(session) = self.sessions.get_mut(&doc_id) {
            session
                .loaded_document_mut()
                .document
                .set_history_label("Cut");
        }
        self.project_history(cx);
        Ok(())
    }

    pub(crate) fn paste_selection(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        let Some(clip) = self.clipboard.clone() else {
            return Err("the clipboard is empty".to_string());
        };
        match clip {
            AppClipboard::SelectionPixels(clip) => self.paste_selection_pixels(clip, cx),
            AppClipboard::Layers(layers) => self.paste_layers(layers, cx),
        }
    }

    fn paste_selection_pixels(
        &mut self,
        clip: ClipboardImage,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let doc_id = self.active_doc_id()?;
        let (doc_w, doc_h) = self.active_document_size()?;
        let (origin_x, origin_y) = self
            .selection_state()
            .map(|(_, selection)| {
                if selection.inverted == Some(true) {
                    (0.0, 0.0)
                } else {
                    (selection.x, selection.y)
                }
            })
            .unwrap_or((0.0, 0.0));
        let max_x = (doc_w - clip.width as f64).max(0.0);
        let max_y = (doc_h - clip.height as f64).max(0.0);
        let x = origin_x.clamp(0.0, max_x);
        let y = origin_y.clamp(0.0, max_y);
        let new_id = self.next_unused_layer_id(&doc_id)?;
        self.sessions
            .get_mut(&doc_id)
            .ok_or_else(|| "active session is missing".to_string())?
            .loaded_document_mut()
            .document
            .add_layer(&new_id, clip.width, clip.height, clip.pixels)
            .map_err(|error| format!("cannot seed the pasted layer: {error}"))?;
        let insert_index = self.insert_index_above_active(&doc_id, cx);
        let applied = self
            .sessions
            .get_mut(&doc_id)
            .ok_or_else(|| "active session is missing".to_string())?
            .loaded_document_mut()
            .document
            .apply_command((
                Command::AddLayer {
                    id: new_id.clone(),
                    name: "Pasted Layer".to_string(),
                    width: clip.width as f64,
                    height: clip.height as f64,
                    index: insert_index,
                    x: Some(x),
                    y: Some(y),
                    layer_type: Some(LayerType::Raster),
                    shape_params: None,
                    text_data: None,
                },
                None,
            ));
        if let Err(error) = applied {
            let _ = self
                .sessions
                .get_mut(&doc_id)
                .map(|session| session.loaded_document_mut().document.remove_layer(&new_id));
            return Err(error.to_string());
        }
        self.sessions
            .mark_history_dirty(&doc_id)
            .map_err(|error| format!("dirty state failed: {error:?}"))?;
        if let Some(session) = self.sessions.get_mut(&doc_id) {
            session
                .loaded_document_mut()
                .document
                .set_history_label("Paste");
        }
        self.project_layers_with_selection(Some(&new_id), cx);
        self.refresh_after_edit(cx)?;
        Ok(())
    }

    pub(crate) fn paste_layers(
        &mut self,
        layers: Vec<CopiedLayer>,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if layers.is_empty() {
            return Err("the clipboard is empty".to_string());
        }
        let doc_id = self.active_doc_id()?;
        let (doc_w, doc_h) = self.active_document_size()?;
        if self.doc_layer_count(&doc_id)? + layers.len() > super::cross_doc::MAX_LAYERS {
            return Err(format!(
                "Target document reached max {} layers",
                super::cross_doc::MAX_LAYERS
            ));
        }
        let insert_index = self.insert_index_above_active(&doc_id, cx);
        let new_ids = self.next_unused_layer_ids(&doc_id, layers.len())?;
        let mut seeded: Vec<String> = Vec::new();
        let mut seeded_masks: Vec<String> = Vec::new();
        let mut applied_count = 0usize;
        for (offset, (copied, new_id)) in layers.into_iter().zip(new_ids.iter()).enumerate() {
            if let Some(image) = copied.pixels {
                if let Err(error) =
                    self.seed_layer(&doc_id, new_id, image.width, image.height, image.pixels)
                {
                    if let Some(session) = self.sessions.get_mut(&doc_id) {
                        let doc = &mut session.loaded_document_mut().document;
                        for _ in 0..applied_count {
                            let _ = doc.apply_command((Command::Undo, None));
                        }
                        for id in &seeded {
                            doc.remove_layer(id);
                        }
                        for id in &seeded_masks {
                            doc.remove_mask(id);
                        }
                    }
                    return Err(error);
                }
                if let Some(layer) = self
                    .sessions
                    .get(&doc_id)
                    .and_then(|session| session.loaded_document().document.get_layer(new_id))
                {
                    layer.grid().prewarm_mips();
                }
                seeded.push(new_id.clone());
            }
            let transform = transform_for_paste(&copied.transform, copied.frame_size, doc_w, doc_h);
            let dx = transform.x - copied.transform.x;
            let dy = transform.y - copied.transform.y;
            let mask = copied.mask.map(|mut mask| {
                mask.transform.x += dx;
                mask.transform.y += dy;
                mask
            });
            if let Some(grid) = copied.mask_grid
                && let Some(session) = self.sessions.get_mut(&doc_id)
            {
                let state =
                    std::sync::Arc::new(photrez_core::raster::mask::MaskStateNode::new(grid, 0));
                session
                    .loaded_document_mut()
                    .document
                    .add_mask_state(new_id, state);
                seeded_masks.push(new_id.clone());
            }
            let (locked, lock_transparency, lock_position, lock_rotation) = if copied.is_background
            {
                (false, copied.lock_transparency, None, None)
            } else {
                (
                    copied.locked,
                    copied.lock_transparency,
                    copied.lock_position,
                    copied.lock_rotation,
                )
            };
            let command = Command::AddLayerWithState {
                id: new_id.clone(),
                name: copied.name,
                width: copied.width,
                height: copied.height,
                index: insert_index + offset,
                transform,
                opacity: copied.opacity,
                blend_mode: copied.blend_mode,
                visible: copied.visible,
                locked,
                layer_type: Some(copied.layer_type),
                shape_params: copied.shape_params,
                text_data: copied.text_data,
                basic_adjustment: copied.basic_adjustment,
                lock_transparency,
                lock_position,
                lock_rotation,
                mask,
                clipping_mask: copied.clipping_mask,
            };
            let applied = self
                .sessions
                .get_mut(&doc_id)
                .ok_or_else(|| "active session is missing".to_string())?
                .loaded_document_mut()
                .document
                .apply_command((command, None));
            if let Err(error) = applied {
                if let Some(session) = self.sessions.get_mut(&doc_id) {
                    let doc = &mut session.loaded_document_mut().document;
                    for _ in 0..applied_count {
                        let _ = doc.apply_command((Command::Undo, None));
                    }
                    for id in &seeded {
                        doc.remove_layer(id);
                    }
                    for id in &seeded_masks {
                        doc.remove_mask(id);
                    }
                }
                return Err(error.to_string());
            }
            applied_count += 1;
        }
        if let Some(session) = self.sessions.get_mut(&doc_id) {
            let doc = &mut session.loaded_document_mut().document;
            if applied_count >= 2 {
                doc.coalesce_native_entries(applied_count, "Paste");
            } else {
                doc.set_history_label("Paste");
            }
        }
        self.sessions
            .mark_history_dirty(&doc_id)
            .map_err(|error| format!("dirty state failed: {error:?}"))?;
        self.project_layers_with_selections(&new_ids, cx);
        self.refresh_after_edit(cx)?;
        self.project_history(cx);
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn set_core_selection_for_test(
        &mut self,
        selection: SelectionState,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        self.apply_selection_command(Command::SetSelection { selection }, cx)
    }

    /// Whether the active document carries a committed pixel selection.
    /// The canvas context menu enables its copy entries on exactly this test.
    pub(crate) fn pixel_selection_present(&self) -> bool {
        self.active_document
            .as_ref()
            .and_then(|doc| self.sessions.get(&doc.doc_id))
            .map(|session| session.loaded_document().content_snapshot())
            .is_some_and(|content| content.selection.is_some())
    }

    pub(crate) fn selection_clipboard_present(&self) -> bool {
        self.clipboard.is_some()
    }

    /// Whether the active layer owns a pixel store (cut and copy need its bitmap).
    pub(crate) fn active_layer_has_bitmap(&self, cx: &Context<Self>) -> bool {
        let Some(doc_id) = self.active_document.as_ref().map(|doc| doc.doc_id.clone()) else {
            return false;
        };
        let Some(session) = self.sessions.get(&doc_id) else {
            return false;
        };
        let state = self.state.read(cx);
        if !state.layers.is_empty() && state.selected_layers.is_empty() {
            return false;
        }
        let Some(core_id) = state
            .layers
            .iter()
            .find(|row| row.id == state.selected_layer)
            .and_then(|row| row.core_id.clone())
        else {
            return false;
        };
        session
            .loaded_document()
            .document
            .get_layer(&core_id)
            .is_some()
    }

    #[cfg(test)]
    pub(crate) fn clipboard_for_test(&self) -> Option<(u32, u32, Vec<u8>)> {
        match self.clipboard.as_ref()? {
            AppClipboard::SelectionPixels(clip) => {
                Some((clip.width, clip.height, clip.pixels.clone()))
            }
            AppClipboard::Layers(_) => None,
        }
    }

    #[cfg(test)]
    pub(crate) fn layer_clipboard_for_test(&self) -> Option<&[CopiedLayer]> {
        match self.clipboard.as_ref()? {
            AppClipboard::Layers(layers) => Some(layers.as_slice()),
            AppClipboard::SelectionPixels(_) => None,
        }
    }
}

/// Keep the original transform when its bounding box intersects the canvas; otherwise center it.
fn transform_for_paste(
    transform: &Transform2D,
    frame_size: (f64, f64),
    doc_w: f64,
    doc_h: f64,
) -> Transform2D {
    let (aabb_x, aabb_y, aabb_w, aabb_h) = layer_aabb(transform, frame_size.0, frame_size.1);
    let intersects =
        aabb_x + aabb_w > 0.0 && aabb_x < doc_w && aabb_y + aabb_h > 0.0 && aabb_y < doc_h;
    if intersects {
        return transform.clone();
    }
    let dx = doc_w / 2.0 - (aabb_x + aabb_w / 2.0);
    let dy = doc_h / 2.0 - (aabb_y + aabb_h / 2.0);
    Transform2D {
        x: transform.x + dx,
        y: transform.y + dy,
        ..transform.clone()
    }
}

/// Whether a document point falls inside the selection's rotated rectangle.
pub(crate) fn selection_contains(selection: &SelectionState, x: f64, y: f64) -> bool {
    let center = crate::app::transform_geometry::Point {
        x: selection.x + selection.width / 2.0,
        y: selection.y + selection.height / 2.0,
    };
    let local = crate::app::transform_geometry::rotate_point(
        crate::app::transform_geometry::Point { x, y },
        center,
        -selection.angle,
    );
    local.x >= selection.x
        && local.x <= selection.x + selection.width
        && local.y >= selection.y
        && local.y <= selection.y + selection.height
}

/// Crop transparent padding from a straight-RGBA crop before it enters the clipboard.
fn trim_transparent(width: usize, height: usize, pixels: &[u8]) -> (u32, u32, Vec<u8>) {
    let mut min_x = width;
    let mut min_y = height;
    let mut max_x = 0usize;
    let mut max_y = 0usize;
    let mut found = false;
    for y in 0..height {
        for x in 0..width {
            if pixels[(y * width + x) * 4 + 3] != 0 {
                found = true;
                min_x = min_x.min(x);
                min_y = min_y.min(y);
                max_x = max_x.max(x);
                max_y = max_y.max(y);
            }
        }
    }
    if !found {
        return (1, 1, vec![0; 4]);
    }
    let crop_w = max_x - min_x + 1;
    let crop_h = max_y - min_y + 1;
    let mut out = vec![0u8; crop_w * crop_h * 4];
    for y in 0..crop_h {
        let src = ((min_y + y) * width + min_x) * 4;
        let dst = y * crop_w * 4;
        out[dst..dst + crop_w * 4].copy_from_slice(&pixels[src..src + crop_w * 4]);
    }
    (crop_w as u32, crop_h as u32, out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn identity() -> Transform2D {
        Transform2D {
            x: 0.0,
            y: 0.0,
            scale_x: 1.0,
            scale_y: 1.0,
            rotation: 0.0,
            flip_h: false,
            flip_v: false,
        }
    }

    fn selection(x: f64, y: f64, width: f64, height: f64, angle: f64) -> SelectionState {
        SelectionState {
            x,
            y,
            width,
            height,
            angle,
            shape: Some(SelectionShape::Rect),
            inverted: None,
        }
    }

    #[test]
    fn an_identity_layer_keeps_the_raw_selection_rect() {
        let mask = App::selection_mask(
            &identity(),
            32.0,
            32.0,
            32,
            32,
            &selection(1.0, 2.0, 4.0, 3.0, 0.0),
        )
        .expect("the selection lies inside the layer");
        assert_eq!((mask.x0, mask.y0, mask.x1, mask.y1), (1, 2, 5, 5));
        assert!(mask.covers(4, 4));
        assert!(!mask.covers(5, 4));
    }

    #[test]
    fn a_rotated_selection_addresses_only_its_rotated_quad() {
        let mask = App::selection_mask(
            &identity(),
            32.0,
            32.0,
            32,
            32,
            &selection(8.0, 8.0, 4.0, 4.0, 45.0),
        )
        .expect("the rotated selection lies inside the layer");
        // A 4x4 square has a 2.828 half-diagonal, so the box spans 7.17..12.83.
        assert_eq!((mask.x0, mask.y0, mask.x1, mask.y1), (7, 7, 13, 13));
        assert!(mask.covers(9, 9), "a point on the rotated quad is inside");
        assert!(
            !mask.covers(7, 10),
            "the box corner is outside the rotated quad"
        );
        assert!(
            !mask.covers(10, 7),
            "the opposite box corner is outside too"
        );
        assert!(!mask.covers(6, 10), "outside the box is never addressed");
    }

    #[test]
    fn a_rotated_and_scaled_layer_keeps_exact_selection_area() {
        let transform = Transform2D {
            x: 3.0,
            y: -2.0,
            scale_x: 0.74,
            scale_y: 0.74,
            rotation: 8.0,
            ..identity()
        };
        let mask = App::selection_mask(
            &transform,
            64.0,
            64.0,
            64,
            64,
            &selection(20.0, 18.0, 20.0, 12.0, 30.0),
        )
        .expect("the selection overlaps the layer");
        let covered = (0..64u32)
            .flat_map(|y| (0..64u32).map(move |x| (x, y)))
            .filter(|(x, y)| mask.covers(*x, *y))
            .count() as f64;
        // 20x12 document pixels cover 240 / 0.74^2 layer pixels; the corner box counts ~2x.
        let expected = 240.0 / (0.74 * 0.74);
        assert!(
            (covered - expected).abs() / expected < 0.15,
            "covered {covered}, expected about {expected}"
        );
    }

    #[test]
    fn a_finite_extreme_angle_keeps_finite_coverage() {
        let mask = App::selection_mask(
            &identity(),
            16.0,
            16.0,
            16,
            16,
            &selection(4.0, 4.0, 8.0, 8.0, 1e308),
        )
        .expect("a finite angle is a valid selection");
        assert!(mask.coverage.cos.is_finite() && mask.coverage.sin.is_finite());
        assert!(mask.covers(8, 8), "the centre stays covered");
    }

    #[test]
    fn a_moved_layer_maps_the_selection_into_layer_local_space() {
        let transform = Transform2D {
            x: 2.0,
            y: -1.0,
            ..identity()
        };
        let mask = App::selection_mask(
            &transform,
            32.0,
            32.0,
            32,
            32,
            &selection(8.0, 8.0, 4.0, 4.0, 0.0),
        )
        .expect("the selection lies inside the layer");
        assert_eq!((mask.x0, mask.y0, mask.x1, mask.y1), (6, 9, 10, 13));
    }

    #[test]
    fn a_scaled_layer_counts_layer_pixels_not_document_pixels() {
        let transform = Transform2D {
            scale_x: 2.0,
            scale_y: 2.0,
            ..identity()
        };
        let mask = App::selection_mask(
            &transform,
            32.0,
            32.0,
            32,
            32,
            &selection(8.0, 8.0, 8.0, 8.0, 0.0),
        )
        .expect("the selection lies inside the layer");
        assert_eq!((mask.x0, mask.y0, mask.x1, mask.y1), (4, 4, 8, 8));
    }

    #[test]
    fn an_ellipse_marquee_addresses_the_inscribed_ellipse() {
        let mut ellipse = selection(4.0, 4.0, 4.0, 4.0, 0.0);
        ellipse.shape = Some(SelectionShape::Ellipse);
        let mask = App::selection_mask(&identity(), 32.0, 32.0, 32, 32, &ellipse)
            .expect("the selection lies inside the layer");
        assert!(mask.covers(6, 6), "the centre is inside the ellipse");
        assert!(!mask.covers(4, 4), "the box corner is outside the ellipse");
        assert!(
            mask.covers(4, 6),
            "the left edge midpoint is on the ellipse"
        );
    }

    #[test]
    fn an_inverted_selection_addresses_the_layer_minus_the_box() {
        let mut inverted = selection(4.0, 4.0, 4.0, 4.0, 0.0);
        inverted.inverted = Some(true);
        let mask = App::selection_mask(&identity(), 8.0, 8.0, 8, 8, &inverted)
            .expect("the selection lies inside the layer");
        assert_eq!(mask.window(8, 8), (0, 0, 8, 8));
        assert!(mask.covers(0, 0));
        assert!(!mask.covers(5, 5));
    }

    #[test]
    fn a_selection_wholly_outside_the_layer_is_empty() {
        let error = App::selection_mask(
            &identity(),
            8.0,
            8.0,
            8,
            8,
            &selection(20.0, 0.0, 4.0, 4.0, 0.0),
        )
        .expect_err("a selection beyond the layer has no pixels");
        assert!(error.contains("empty"), "{error}");
    }
}
