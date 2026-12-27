//! What each tool writes when a gesture commits: selection, move, shape, text,
//! gradient, bucket and eyedropper, through the one region helper.

use super::*;
use crate::app::tool_settings::shape_gradient_from_paint;
use photrez_core::document::content::Transform2D;
use photrez_core::document::layer_params::{ShapeFillKind, ShapeGradient};
#[derive(Clone, PartialEq, Debug, Default, gpui_kit::Action)]
#[action(namespace = photrez, no_json)]
pub(crate) struct FillForegroundAction;

#[derive(Clone, PartialEq, Debug, Default, gpui_kit::Action)]
#[action(namespace = photrez, no_json)]
pub(crate) struct FillBackgroundAction;

/// A Line has no interior, so a gradient has nothing to paint. Keep the
/// foreground fallback there; closed shapes keep the requested gradient.
fn shape_fill_for_kind(
    kind: &ShapeKind,
    mode: ShapeFillKind,
    fill_enabled: bool,
    gradient: Option<ShapeGradient>,
    color: String,
) -> ShapeFill {
    if mode == ShapeFillKind::Gradient
        && kind != &ShapeKind::Line
        && let Some(gradient) = gradient
    {
        return ShapeFill {
            kind: ShapeFillKind::Gradient,
            color: gradient.stops[0].color.clone(),
            gradient: Some(gradient),
        };
    }
    ShapeFill {
        gradient: None,
        kind: if fill_enabled {
            ShapeFillKind::Solid
        } else {
            ShapeFillKind::None
        },
        color,
    }
}

/// The selection constraint one paint kernel applies: its coarse box plus exact membership.
pub(super) struct SelectionFill {
    pub mask: (i32, i32, i32, i32),
    pub inverted: bool,
    pub coverage: crate::app::selection::SelectionCoverage,
}

impl SelectionFill {
    /// Kernel mask arguments; a rectangular coarse box lets `apply_exact` trim.
    fn kernel_mask(&self) -> (bool, i32, i32, i32, i32, u32, bool) {
        if self.inverted {
            (false, 0, 0, 0, 0, 0, false)
        } else {
            (
                true,
                self.mask.0,
                self.mask.1,
                self.mask.2,
                self.mask.3,
                0,
                false,
            )
        }
    }

    /// Keep only the pixels the exact document-space selection covers.
    fn apply_exact(&self, base: &[u8], filled: &mut [u8], width: u32, height: u32) {
        let (left, top, right, bottom) = if self.inverted {
            (0, 0, width as i32, height as i32)
        } else {
            (
                self.mask.0.max(0).min(width as i32),
                self.mask.1.max(0).min(height as i32),
                (self.mask.0 + self.mask.2).max(0).min(width as i32),
                (self.mask.1 + self.mask.3).max(0).min(height as i32),
            )
        };
        for y in top..bottom {
            for x in left..right {
                if self.coverage.covers(x, y) {
                    continue;
                }
                let at = ((y as usize * width as usize) + x as usize) * 4;
                filled[at..at + 4].copy_from_slice(&base[at..at + 4]);
            }
        }
    }
}

/// Clamp a layer-local box to the layer and return the i32 kernel mask tuple.
fn clamped_mask(
    min_x: f64,
    min_y: f64,
    max_x: f64,
    max_y: f64,
    layer_width: f64,
    layer_height: f64,
) -> (i32, i32, i32, i32) {
    let clamp_x = |value: f64| value.clamp(0.0, layer_width.max(0.0));
    let clamp_y = |value: f64| value.clamp(0.0, layer_height.max(0.0));
    let left = clamp_x(min_x.floor()) as i32;
    let top = clamp_y(min_y.floor()) as i32;
    let right = clamp_x(max_x.ceil()) as i32;
    let bottom = clamp_y(max_y.ceil()) as i32;
    (left, top, right - left, bottom - top)
}

impl App {
    pub(super) fn apply_selection(
        &mut self,
        rect: (f64, f64, f64, f64),
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let (x, y, width, height) = rect;
        let shape = match self.state.read(cx).selection_shape {
            SelectionShape::Rect => CoreSelectionShape::Rect,
            SelectionShape::Ellipse => CoreSelectionShape::Ellipse,
        };
        let selection = SelectionState {
            x,
            y,
            width,
            height,
            angle: 0.0,
            shape: Some(shape),
            inverted: None,
        };
        let doc_id = self.active_doc_id()?;
        self.apply_core_command(&doc_id, Command::SetSelection { selection }, false, cx)
    }

    pub(super) fn apply_move(
        &mut self,
        start: (f64, f64),
        end: (f64, f64),
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let ids = self.selected_core_ids(cx);
        if ids.is_empty() {
            return Err("no layer is selected".to_string());
        }
        let content = self
            .active_document
            .as_ref()
            .and_then(|document| self.sessions.get(&document.doc_id))
            .map(|session| session.loaded_document().content_snapshot())
            .ok_or_else(|| "loaded content is missing".to_string())?;
        let doc_id = self.active_doc_id()?;
        if ids.len() == 1 {
            let id = ids
                .into_iter()
                .next()
                .ok_or_else(|| "the selected layer is missing from the document".to_string())?;
            let layer = content
                .layers
                .iter()
                .find(|layer| layer.id == id)
                .ok_or_else(|| "the selected layer is missing from the document".to_string())?;
            // Core rejects a move patch on a locked layer; send nothing instead.
            if (end.0 - start.0 != 0.0 || end.1 - start.1 != 0.0)
                && (layer.locked || crate::app::transform_geometry::effective_lock_position(layer))
            {
                return Ok(());
            }
            let transform = TransformPatch {
                x: layer.transform.x + end.0 - start.0,
                y: layer.transform.y + end.1 - start.1,
                scale_x: layer.transform.scale_x,
                scale_y: layer.transform.scale_y,
                rotation: layer.transform.rotation,
                flip_h: Some(layer.transform.flip_h),
                flip_v: Some(layer.transform.flip_v),
            };
            return self.apply_core_command(
                &doc_id,
                Command::TransformLayer { id, transform },
                true,
                cx,
            );
        }
        let patches: Vec<photrez_core::protocol::TransformLayerEntry> = ids
            .into_iter()
            .filter_map(|id| {
                content
                    .layers
                    .iter()
                    .find(|layer| layer.id == id)
                    // A lock violation rejects the whole batch, so locked members send no patch.
                    .filter(|layer| {
                        !((end.0 - start.0 != 0.0 || end.1 - start.1 != 0.0)
                            && (layer.locked
                                || crate::app::transform_geometry::effective_lock_position(layer)))
                    })
                    .map(|layer| {
                        let transform = TransformPatch {
                            x: layer.transform.x + end.0 - start.0,
                            y: layer.transform.y + end.1 - start.1,
                            scale_x: layer.transform.scale_x,
                            scale_y: layer.transform.scale_y,
                            rotation: layer.transform.rotation,
                            flip_h: Some(layer.transform.flip_h),
                            flip_v: Some(layer.transform.flip_v),
                        };
                        photrez_core::protocol::TransformLayerEntry {
                            id: id.clone(),
                            transform,
                        }
                    })
            })
            .collect();
        self.apply_core_command(&doc_id, Command::GroupTransformLayers { patches }, true, cx)
    }

    /// The shape the Shape tool would commit for `rect`; shared by preview and commit.
    pub(crate) fn shape_params_for_rect(
        &self,
        rect: (f64, f64, f64, f64),
        cx: &Context<Self>,
    ) -> ShapeParams {
        let (_, _, width, height) = rect;
        let (
            kind,
            fill_mode,
            fill_enabled,
            stroke_enabled,
            stroke_width,
            stroke_color,
            radius,
            arrow_head,
            color,
        ) = {
            let state = self.state.read(cx);
            (
                state.shape_kind,
                state.shape_fill_mode,
                state.shape_fill,
                state.shape_stroke,
                state.shape_stroke_width,
                hex_color(state.shape_stroke_color),
                state.shape_radius,
                state.shape_arrow_head,
                hex_color(state.fg_color),
            )
        };
        let gradient = if fill_mode == ShapeFillKind::Gradient && kind != ShapeKind::Line {
            Some(shape_gradient_from_paint(
                self.state.read(cx),
                width,
                height,
                None,
            ))
        } else {
            None
        };
        let fill = shape_fill_for_kind(&kind, fill_mode, fill_enabled, gradient, color);
        // Visibility guard: if both fill and stroke are disabled, enable stroke.
        let effective_stroke = if fill.kind == ShapeFillKind::None && !stroke_enabled {
            true
        } else {
            stroke_enabled
        };
        ShapeParams {
            kind,
            width,
            height,
            radius: radius.clamp(0.0, width.min(height) / 2.0),
            fill,
            stroke: ShapeStroke {
                enabled: effective_stroke,
                color: stroke_color,
                width: stroke_width.max(1.0),
            },
            arrow_head: kind == ShapeKind::Line && arrow_head,
        }
    }

    pub(super) fn apply_shape_gesture(
        &mut self,
        pending: &PendingGesture,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        const MIN_DRAG_PX: f64 = 3.0;
        let screen_dist = (pending.last_screen.0 - pending.start_screen.0)
            .hypot(pending.last_screen.1 - pending.start_screen.1);
        if screen_dist < MIN_DRAG_PX {
            // A click on an existing shape selects it instead of creating a 1x1 shape.
            let hit_shape_id = self
                .active_document
                .as_ref()
                .and_then(|document| self.sessions.get(&document.doc_id))
                .map(|session| session.loaded_document().content_snapshot())
                .and_then(|content| {
                    content.layers.iter().find_map(|layer| {
                        if !layer.visible
                            || layer.locked
                            || !matches!(layer.layer_type, LayerType::Shape)
                        {
                            return None;
                        }
                        let (frame_w, frame_h) =
                            crate::app::transform_geometry::layer_frame_size(layer);
                        let local = crate::app::transform_geometry::document_to_layer_local(
                            pending.start.0,
                            pending.start.1,
                            &layer.transform,
                            frame_w,
                            frame_h,
                        );
                        (local.x >= 0.0
                            && local.x <= frame_w
                            && local.y >= 0.0
                            && local.y <= frame_h)
                            .then(|| layer.id.clone())
                    })
                });
            if let Some(shape_id) = hit_shape_id {
                self.project_layers_with_selection(Some(shape_id.as_str()), cx);
                cx.notify();
            }
            return Ok(());
        }
        let kind = self.state.read(cx).shape_kind;
        let shape_box = compute_shape_box(
            kind,
            pending.start,
            pending.last,
            pending.shift,
            pending.alt,
        );
        let rect = (
            shape_box.doc_x,
            shape_box.doc_y,
            shape_box.width,
            shape_box.height,
        );
        let params = self.shape_params_for_rect(rect, cx);
        let margin = photrez_core::render::shape_render_margin(&params);
        let (bitmap_w, bitmap_h) = photrez_core::render::shape_raster_dimensions(&params)
            .unwrap_or((
                shape_box.width.ceil().max(1.0) as u32,
                shape_box.height.ceil().max(1.0) as u32,
            ));
        let doc_id = self.active_doc_id()?;
        let id = self.next_unused_layer_id(&doc_id)?;
        let insert_index = self.insert_index_above_active(&doc_id, cx);
        let result = self.apply_core_command(
            &doc_id,
            Command::AddLayerWithState {
                id: id.clone(),
                name: "Shape".to_string(), // i18n-exempt: layer name set by the shape tool
                width: f64::from(bitmap_w),
                height: f64::from(bitmap_h),
                index: insert_index,
                transform: Transform2D {
                    x: shape_box.doc_x - margin,
                    y: shape_box.doc_y - margin,
                    scale_x: 1.0,
                    scale_y: 1.0,
                    rotation: 0.0,
                    flip_h: shape_box.flip_h,
                    flip_v: shape_box.flip_v,
                },
                opacity: 1.0,
                blend_mode: photrez_core::document::content::BlendMode::Normal,
                visible: true,
                locked: false,
                layer_type: Some(LayerType::Shape),
                shape_params: Some(params),
                text_data: None,
            },
            true,
            cx,
        );
        if result.is_ok() {
            self.project_layers_with_selection(Some(id.as_str()), cx);
        }
        result
    }

    pub(super) fn apply_text(
        &mut self,
        at: (f64, f64),
        box_rect: Option<(f64, f64, f64, f64)>,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        self.refresh_smart_text_size(cx);
        let (
            color,
            font_size,
            font_weight,
            italic,
            align,
            stroke,
            underline,
            strikethrough,
            uppercase,
            font_family,
        ) = {
            let state = self.state.read(cx);
            (
                hex_color(state.fg_color),
                state.text_font_size,
                state.text_font_weight,
                state.text_italic,
                state.text_align,
                photrez_core::document::layer_params::TextStroke {
                    width: state.text_stroke_width,
                    color: crate::palette::to_hex(state.text_stroke_color),
                    align: Some(state.text_stroke_align),
                },
                state.text_underline,
                state.text_strikethrough,
                state.text_uppercase,
                state.text_font_family.clone(),
            )
        };
        let mut data = TextData {
            content: String::new(),
            font_family,
            font_size,
            font_weight,
            font_style: if italic {
                photrez_core::document::layer_params::TextFontStyle::Italic
            } else {
                photrez_core::document::layer_params::TextFontStyle::Normal
            },
            align,
            color,
            stroke,
            underline: Some(underline),
            strikethrough: Some(strikethrough),
            uppercase: Some(uppercase),
            ..Default::default()
        };
        let (origin, layer_width, layer_height) = match box_rect {
            Some((x, y, width, height)) => {
                data.box_mode = photrez_core::document::layer_params::TextBoxMode::Area;
                data.box_width = width.max(1.0);
                data.box_height = height.max(1.0);
                ((x, y), data.box_width, data.box_height)
            }
            None => {
                // The metadata box is the ink, so Move frames the word; an empty draft is 1x1.
                let (width, height) =
                    photrez_core::render::rasterize_text_preview(&data, Some(crate::INTER))
                        .map(|(width, height, _)| (f64::from(width), f64::from(height)))
                        .unwrap_or((1.0, 1.0));
                (at, width, height)
            }
        };
        let doc_id = self.active_doc_id()?;
        let id = self.next_unused_layer_id(&doc_id)?;
        let edit_id = id.clone();
        let insert_index = self.insert_index_above_active(&doc_id, cx);
        self.apply_core_command(
            &doc_id,
            Command::AddLayer {
                id,
                name: format!("Text at {:.0},{:.0}", origin.0, origin.1),
                width: layer_width,
                height: layer_height,
                index: insert_index,
                x: Some(origin.0),
                y: Some(origin.1),
                layer_type: Some(LayerType::Text),
                shape_params: None,
                text_data: Some(data.clone()),
            },
            true,
            cx,
        )?;
        self.begin_text_edit(edit_id, origin.0, origin.1, data, cx);
        Ok(())
    }

    /// The selection as a layer-local constraint: coarse kernel box plus exact membership.
    pub(super) fn selection_fill_mask(
        &self,
        cx: &Context<Self>,
        transform: &Transform2D,
        layer_width: f64,
        layer_height: f64,
    ) -> Option<SelectionFill> {
        let doc_id = self.active_document.as_ref()?.doc_id.clone();
        let selection = self
            .sessions
            .get(&doc_id)?
            .loaded_document()
            .content_snapshot()
            .selection?;
        let _ = cx;
        let inverted = selection.inverted.unwrap_or(false);
        let coverage = crate::app::selection::SelectionCoverage::new(
            transform,
            layer_width,
            layer_height,
            selection,
        );
        if crate::app::transform_geometry::is_identity_transform(transform)
            && selection.angle == 0.0
        {
            return Some(SelectionFill {
                mask: clamped_mask(
                    selection.x,
                    selection.y,
                    selection.x + selection.width,
                    selection.y + selection.height,
                    layer_width,
                    layer_height,
                ),
                inverted,
                coverage,
            });
        }
        let corners = crate::app::transform_geometry::rotated_rect_corners(
            selection.x,
            selection.y,
            selection.width,
            selection.height,
            selection.angle,
        );
        let mut min_x = f64::INFINITY;
        let mut min_y = f64::INFINITY;
        let mut max_x = f64::NEG_INFINITY;
        let mut max_y = f64::NEG_INFINITY;
        for corner in corners {
            let local = crate::app::transform_geometry::document_to_layer_local(
                corner.x,
                corner.y,
                transform,
                layer_width,
                layer_height,
            );
            min_x = min_x.min(local.x);
            min_y = min_y.min(local.y);
            max_x = max_x.max(local.x);
            max_y = max_y.max(local.y);
        }
        Some(SelectionFill {
            mask: clamped_mask(min_x, min_y, max_x, max_y, layer_width, layer_height),
            inverted,
            coverage,
        })
    }

    pub(crate) fn apply_gradient(
        &mut self,
        start: (f64, f64),
        end: (f64, f64),
        shift: bool,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let snapshot = self
            .capture_paint(false, cx)
            .map_err(|error| format!("Gradient: {error}"))?;
        let end = if shift {
            snap_angle_45(start, end)
        } else {
            end
        };
        let (fg, bg, radial, reverse, fg_transparent) = {
            let state = self.state.read(cx);
            (
                state.fg_color,
                state.bg_color,
                state.gradient_radial,
                state.gradient_reverse,
                state.gradient_fg_transparent,
            )
        };
        // Fade the foreground first, then Reverse swaps, matching the Shape fill.
        let (mut from, mut to) = (fg, bg);
        if fg_transparent {
            to = [fg[0], fg[1], fg[2], 0];
        }
        if reverse {
            std::mem::swap(&mut from, &mut to);
        }
        let local_start = crate::app::transform_geometry::document_to_layer_local(
            start.0,
            start.1,
            &snapshot.transform,
            f64::from(snapshot.width),
            f64::from(snapshot.height),
        );
        let local_end = crate::app::transform_geometry::document_to_layer_local(
            end.0,
            end.1,
            &snapshot.transform,
            f64::from(snapshot.width),
            f64::from(snapshot.height),
        );
        let selection_fill = self.selection_fill_mask(
            cx,
            &snapshot.transform,
            f64::from(snapshot.width),
            f64::from(snapshot.height),
        );
        let (has_mask, mx, my, mw, mh, shape, inverted) = selection_fill
            .as_ref()
            .map_or((false, 0, 0, 0, 0, 0, false), SelectionFill::kernel_mask);
        self.apply_paint_snapshot(
            snapshot,
            "Gradient",
            move |snapshot, base| {
                let mut filled = photrez_core::raster::kernel::gradient_fill(
                    base,
                    snapshot.width,
                    snapshot.height,
                    u32::from(radial),
                    local_start.x,
                    local_start.y,
                    local_end.x,
                    local_end.y,
                    &[0.0, 1.0],
                    &[
                        from[0], from[1], from[2], from[3], to[0], to[1], to[2], to[3],
                    ],
                    has_mask,
                    mx,
                    my,
                    mw,
                    mh,
                    shape,
                    inverted,
                );
                if let Some(fill) = &selection_fill {
                    fill.apply_exact(base, &mut filled, snapshot.width, snapshot.height);
                }
                if snapshot.lock_transparency {
                    preserve_locked_alpha(base, &mut filled);
                }
                Some(filled)
            },
            cx,
        )
    }

    pub(crate) fn fill_bucket(&mut self, x: f64, y: f64, cx: &mut Context<Self>) {
        let result = (|| {
            let snapshot = self
                .capture_paint(false, cx)
                .map_err(|error| format!("Fill: {error}"))?;
            let (color, tolerance, contiguous) = {
                let state = self.state.read(cx);
                (
                    state.fg_color,
                    state.fill_tolerance.min(255),
                    state.fill_contiguous,
                )
            };
            let selection_fill = self.selection_fill_mask(
                cx,
                &snapshot.transform,
                f64::from(snapshot.width),
                f64::from(snapshot.height),
            );
            let local = crate::app::transform_geometry::document_to_layer_local(
                x,
                y,
                &snapshot.transform,
                f64::from(snapshot.width),
                f64::from(snapshot.height),
            );
            if !local.x.is_finite()
                || !local.y.is_finite()
                || local.x < 0.0
                || local.y < 0.0
                || local.x >= f64::from(snapshot.width)
                || local.y >= f64::from(snapshot.height)
            {
                return Ok(());
            }
            let sx = local.x as u32;
            let sy = local.y as u32;
            if let Some(fill) = &selection_fill
                && !fill.coverage.covers(sx as i32, sy as i32)
            {
                let message = crate::i18n::t("status.fillOutsideSelection");
                self.show_warning_once(message, cx);
                return Ok(());
            }
            self.apply_paint_snapshot(
                snapshot,
                "Fill",
                move |snapshot, base| {
                    // Exact membership both admits the seed and blocks traversal.
                    let allowed = |x: i32, y: i32| {
                        selection_fill
                            .as_ref()
                            .is_none_or(|fill| fill.coverage.covers(x, y))
                    };
                    let mut filled = photrez_core::raster::kernel::flood_fill_masked(
                        base,
                        snapshot.width,
                        snapshot.height,
                        sx,
                        sy,
                        color[0] as u32,
                        color[1] as u32,
                        color[2] as u32,
                        color[3] as u32,
                        tolerance,
                        allowed,
                        contiguous,
                    );
                    if snapshot.lock_transparency {
                        preserve_locked_alpha(base, &mut filled);
                    }
                    Some(filled)
                },
                cx,
            )
        })();
        if let Err(error) = result {
            self.show_action_error(error, cx);
        }
    }

    pub(crate) fn fill_foreground_action(
        &mut self,
        _: &FillForegroundAction,
        cx: &mut Context<Self>,
    ) {
        if self.state.read(cx).active_tool == ToolId::Crop {
            return;
        }
        self.fill_selected_layer(true, cx);
    }

    pub(crate) fn fill_background_action(
        &mut self,
        _: &FillBackgroundAction,
        cx: &mut Context<Self>,
    ) {
        if self.state.read(cx).active_tool == ToolId::Crop {
            return;
        }
        self.fill_selected_layer(false, cx);
    }

    /// Fill the layer with the foreground/background colour inside the transformed selection mask, honouring layer locks.
    fn fill_selected_layer(&mut self, foreground: bool, cx: &mut Context<Self>) {
        let result = (|| {
            let color = {
                let state = self.state.read(cx);
                if foreground {
                    state.fg_color
                } else {
                    state.bg_color
                }
            };
            let snapshot = self
                .capture_paint(false, cx)
                .map_err(|error| format!("Fill: {error}"))?;
            let selection_fill = self.selection_fill_mask(
                cx,
                &snapshot.transform,
                f64::from(snapshot.width),
                f64::from(snapshot.height),
            );
            let (has_mask, mx, my, mw, mh, shape, inverted) = selection_fill
                .as_ref()
                .map_or((false, 0, 0, 0, 0, 0, false), SelectionFill::kernel_mask);
            let label = if foreground {
                "Fill Foreground"
            } else {
                "Fill Background"
            };
            self.apply_paint_snapshot(
                snapshot,
                label,
                move |snapshot, base| {
                    // A constant two-stop gradient paints the mask with one solid colour.
                    let mut filled = photrez_core::raster::kernel::gradient_fill(
                        base,
                        snapshot.width,
                        snapshot.height,
                        0,
                        0.0,
                        0.0,
                        f64::from(snapshot.width),
                        0.0,
                        &[0.0, 1.0],
                        &[
                            color[0], color[1], color[2], color[3], color[0], color[1], color[2],
                            color[3],
                        ],
                        has_mask,
                        mx,
                        my,
                        mw,
                        mh,
                        shape,
                        inverted,
                    );
                    if let Some(fill) = &selection_fill {
                        fill.apply_exact(base, &mut filled, snapshot.width, snapshot.height);
                    }
                    if snapshot.lock_transparency {
                        preserve_locked_alpha(base, &mut filled);
                    }
                    Some(filled)
                },
                cx,
            )
        })();
        if let Err(error) = result {
            self.show_action_error(error, cx);
        }
    }

    fn sample_composited_pixel(&self, x: f64, y: f64) -> Result<[u8; 4], String> {
        let doc_id = self.active_doc_id()?;
        let (doc_w, doc_h) = self.active_document_size()?;
        let px = (x.max(0.0) as u32).min((doc_w as u32).saturating_sub(1));
        let py = (y.max(0.0) as u32).min((doc_h as u32).saturating_sub(1));
        let composite = {
            let loaded = self
                .sessions
                .get(&doc_id)
                .ok_or_else(|| "active session is missing".to_string())?
                .loaded_document();
            let content = loaded.content_snapshot();
            photrez_core::render::compositor::composite_view_in_region_with_font_data(
                content,
                &loaded.document,
                Some(crate::INTER),
                photrez_core::render::compositor::CompositeRegion {
                    x: px,
                    y: py,
                    width: 1,
                    height: 1,
                },
            )
            .map_err(|error| error.to_string())?
        };
        if composite.region.width == 0 || composite.region.height == 0 {
            return Err("the eyedropper is outside the document".to_string());
        }
        let rgba = &composite.pixels[0..4];
        Ok([rgba[0], rgba[1], rgba[2], rgba[3]])
    }

    pub(super) fn sample_color_picker_at(&mut self, x: f64, y: f64, cx: &mut Context<Self>) {
        match self.sample_composited_pixel(x, y) {
            Ok(color) => {
                self.sample_color_picker_pixel(color, cx);
                self.set_status_error(None, cx);
            }
            Err(error) => self.show_action_error(error, cx),
        }
    }

    pub(super) fn sample_eyedropper(&mut self, x: f64, y: f64, cx: &mut Context<Self>) {
        let result = self.sample_composited_pixel(x, y).map(|color| {
            let auto_copy = self.state.read(cx).auto_copy_hex;
            self.state.update(cx, |state, _| state.fg_color = color);
            if auto_copy {
                cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(hex_color(color)));
            }
        });
        if let Err(error) = result {
            self.show_action_error(error, cx);
        } else {
            self.set_status_error(None, cx);
        }
        cx.notify();
    }

    pub(crate) fn apply_pixel_region(
        &mut self,
        target: PaintTarget,
        filled: Vec<u8>,
        label: &str,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if filled == target.base_pixels {
            return Ok(());
        }
        let width = target.width as usize;
        let height = target.height as usize;
        let Some((min_x, min_y, region_w, region_h)) =
            tight_changed_region(&target.base_pixels, &filled, width, height)
        else {
            return Ok(());
        };
        let mut region = Vec::with_capacity(region_w * region_h * 4);
        for y in min_y..min_y + region_h {
            let start = (y * width + min_x) * 4;
            region.extend_from_slice(&filled[start..start + region_w * 4]);
        }
        let PaintTarget {
            doc_id, layer_id, ..
        } = target;
        let committed = {
            let session = self
                .sessions
                .get_mut(&doc_id)
                .ok_or_else(|| "active session is missing".to_string())?;
            session.loaded_document_mut().document.write_region(
                &layer_id,
                min_x as i64,
                min_y as i64,
                region_w,
                region_h,
                region,
            )
        };
        if committed.is_none() {
            return Err("pixel region write was refused".to_string());
        }
        self.sessions
            .mark_history_dirty(&doc_id)
            .map_err(|error| format!("dirty state failed: {error:?}"))?;
        if let Some(session) = self.sessions.get_mut(&doc_id) {
            session
                .loaded_document_mut()
                .document
                .set_history_label(label);
        }
        let refreshed = self.refresh_after_edit(cx);
        self.refresh_layer_thumbs(&doc_id);
        refreshed
    }
}

/// Keep every destination pixel's original alpha while RGB blends.
pub(crate) fn preserve_locked_alpha(base: &[u8], painted: &mut [u8]) {
    for (dst, src) in painted
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(base.as_chunks::<4>().0)
    {
        if src[3] == 0 {
            dst.fill(0);
        } else {
            dst[3] = src[3];
        }
    }
}

/// The tight bounding box of pixels that differ, as (x, y, width, height).
pub(crate) fn tight_changed_region(
    base: &[u8],
    filled: &[u8],
    width: usize,
    height: usize,
) -> Option<(usize, usize, usize, usize)> {
    let mut min_x = usize::MAX;
    let mut min_y = usize::MAX;
    let mut max_x = 0usize;
    let mut max_y = 0usize;
    let mut changed = false;
    for y in 0..height {
        for x in 0..width {
            let at = (y * width + x) * 4;
            if filled[at..at + 4] != base[at..at + 4] {
                changed = true;
                min_x = min_x.min(x);
                max_x = max_x.max(x);
                min_y = min_y.min(y);
                max_y = max_y.max(y);
            }
        }
    }
    changed.then(|| (min_x, min_y, max_x - min_x + 1, max_y - min_y + 1))
}

#[cfg(test)]
mod tests {
    use super::*;
    use photrez_core::document::layer_params::ShapeGradientStop;

    fn gradient() -> ShapeGradient {
        ShapeGradient {
            stops: vec![ShapeGradientStop {
                position: 0.0,
                color: "#112233".to_owned(),
            }],
            ..Default::default()
        }
    }

    #[test]
    fn a_partial_fill_reports_only_the_changed_box() {
        let base = [0u8; 4 * 16];
        let mut filled = base;
        let at = (2 * 4 + 1) * 4;
        filled[at..at + 4].copy_from_slice(&[1, 2, 3, 4]);
        assert_eq!(
            tight_changed_region(&base, &filled, 4, 4),
            Some((1, 2, 1, 1))
        );
        assert_eq!(tight_changed_region(&base, &base, 4, 4), None);
    }

    #[test]
    fn an_extreme_selection_box_clamps_to_the_layer() {
        assert_eq!(
            clamped_mask(
                -2147483648.0,
                -2147483648.0,
                2147483648.0,
                2147483648.0,
                32.0,
                32.0
            ),
            (0, 0, 32, 32),
            "a full i32 span cannot overflow the mask"
        );
        assert_eq!(
            clamped_mask(10.4, 2.6, 14.6, 8.2, 32.0, 32.0),
            (10, 2, 5, 7)
        );
    }

    #[test]
    fn line_shape_keeps_the_foreground_fill_instead_of_a_gradient() {
        let line = shape_fill_for_kind(
            &ShapeKind::Line,
            ShapeFillKind::Gradient,
            true,
            Some(gradient()),
            "#abcdef".to_owned(),
        );
        assert_eq!(line.kind, ShapeFillKind::Solid);
        assert_eq!(line.color, "#abcdef");
        assert!(line.gradient.is_none());

        let rect = shape_fill_for_kind(
            &ShapeKind::Rect,
            ShapeFillKind::Gradient,
            true,
            Some(gradient()),
            "#abcdef".to_owned(),
        );
        assert_eq!(rect.kind, ShapeFillKind::Gradient);
        assert_eq!(rect.color, "#112233");
        assert!(rect.gradient.is_some());
    }

    #[test]
    fn locked_alpha_keeps_transparent_and_semi_transparent_pixels() {
        let base = [0, 0, 0, 0, 10, 20, 30, 128, 40, 50, 60, 255];
        let mut painted = [9, 9, 9, 255, 9, 9, 9, 255, 9, 9, 9, 255];
        preserve_locked_alpha(&base, &mut painted);
        assert_eq!(&painted[0..4], &[0, 0, 0, 0], "a clear pixel stays clear");
        assert_eq!(&painted[4..8], &[9, 9, 9, 128], "alpha is preserved");
        assert_eq!(&painted[8..12], &[9, 9, 9, 255]);
    }
}
