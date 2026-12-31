//! Projecting the core document into shell state: the layer rows, the selection
//! they carry, the group overlay frame and the thumbnail refresh.

use super::*;

enum SelectionOverride<'a> {
    Preserve,
    Single(&'a str),
    Multiple(&'a [String]),
}

impl App {
    /// Project the loaded core layers onto the shell's layer rows.
    ///
    /// Row ids are positions in this projection; the selection is preserved by
    /// core layer id so a reprojection after a command does not move the user
    /// to another layer.
    pub(crate) fn project_layers(&mut self, cx: &mut Context<Self>) {
        self.project_layers_inner(SelectionOverride::Preserve, true, cx);
    }

    /// Reproject selection and row state without rebuilding layer thumbnails.
    pub(crate) fn project_layers_selection_only(&mut self, cx: &mut Context<Self>) {
        self.project_layers_inner(SelectionOverride::Preserve, false, cx);
    }

    /// Project the layers and force `selected` as the selected core layer.
    /// Layer creation passes the new id so it becomes active, matching the
    /// editor; plain reprojection keeps the user's selection.
    pub(crate) fn project_layers_with_selection(
        &mut self,
        selected: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        let mode = match selected {
            Some(id) => SelectionOverride::Single(id),
            None => SelectionOverride::Preserve,
        };
        self.project_layers_inner(mode, true, cx);
    }

    /// Project the layers and select every core id in `selected_ids`.
    pub(crate) fn project_layers_with_selections(
        &mut self,
        selected_ids: &[String],
        cx: &mut Context<Self>,
    ) {
        let mode = if selected_ids.is_empty() {
            SelectionOverride::Preserve
        } else {
            SelectionOverride::Multiple(selected_ids)
        };
        self.project_layers_inner(mode, true, cx);
    }

    fn project_layers_inner(
        &mut self,
        selection_override: SelectionOverride<'_>,
        refresh_thumbs: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(doc_id) = self
            .active_document
            .as_ref()
            .map(|document| document.doc_id.clone())
        else {
            return;
        };
        let layers = self
            .sessions
            .get(&doc_id)
            .map(|session| session.loaded_document().content_snapshot())
            .map(|content| content.layers.to_vec())
            .unwrap_or_default();
        // A layer owns pixels only when the document holds a pixel store for
        // it; `resource_id` is minted for shape and text layers too.
        let pixel_layers: std::collections::HashSet<String> = self
            .sessions
            .get(&doc_id)
            .map(|session| session.loaded_document())
            .map(|loaded| {
                layers
                    .iter()
                    .filter(|layer| loaded.document.get_layer(&layer.id).is_some())
                    .map(|layer| layer.id.clone())
                    .collect()
            })
            .unwrap_or_default();
        self.state.update(cx, |state, _| {
            let preserve_empty_selection =
                matches!(selection_override, SelectionOverride::Preserve)
                    && state.selected_layers.is_empty()
                    && state.layers.iter().any(|row| {
                        row.core_id
                            .as_ref()
                            .is_some_and(|core_id| layers.iter().any(|layer| layer.id == *core_id))
                    });
            // Keep the order the selection was built in (keyboard extend
            // appends rows in visit order); layer row order is not the same
            // thing and must not reorder the selection.
            let previous_selected: Vec<String> = state
                .selected_layers
                .iter()
                .filter_map(|id| state.layers.iter().find(|row| row.id == *id))
                .filter_map(|row| row.core_id.clone())
                .collect();
            let selected_core = match selection_override {
                SelectionOverride::Single(id) => Some(id.to_string()),
                SelectionOverride::Multiple(ids) => ids.first().cloned(),
                SelectionOverride::Preserve => state
                    .layers
                    .iter()
                    .find(|row| row.id == state.selected_layer)
                    .and_then(|row| row.core_id.clone()),
            };
            state.layers = layers
                .iter()
                .enumerate()
                .map(|(index, layer)| crate::state::LayerRow {
                    id: index as u64,
                    name: layer.name.clone(),
                    core_id: Some(layer.id.clone()),
                })
                .collect();
            state.layer_flags = layers
                .iter()
                .map(|layer| crate::state::LayerFlags {
                    visible: layer.visible,
                    locked: layer.locked,
                    has_adjustments: layer.is_adjusted(),
                    lock_transparency: layer.lock_transparency.unwrap_or(false),
                    lock_position: layer.lock_position.unwrap_or(false),
                    lock_rotation: layer.lock_rotation.unwrap_or(false),
                    is_background: layer.is_background.unwrap_or(false),
                    is_text: matches!(
                        layer.layer_type,
                        photrez_core::document::content::LayerType::Text
                    ),
                })
                .collect();
            let selected_core_for_props = selected_core.clone();
            state.selected_layer = selected_core
                .and_then(|core_id| {
                    state
                        .layers
                        .iter()
                        .find(|row| row.core_id.as_deref() == Some(core_id.as_str()))
                        .map(|row| row.id)
                })
                .or_else(|| state.layers.first().map(|row| row.id))
                .unwrap_or(0);
            let mut mapped: Vec<u64> = match selection_override {
                SelectionOverride::Single(_) => Vec::new(),
                SelectionOverride::Multiple(ids) => ids
                    .iter()
                    .filter_map(|core_id| {
                        state
                            .layers
                            .iter()
                            .find(|row| row.core_id.as_deref() == Some(core_id.as_str()))
                            .map(|row| row.id)
                    })
                    .collect(),
                SelectionOverride::Preserve => previous_selected
                    .iter()
                    .filter_map(|core_id| {
                        state
                            .layers
                            .iter()
                            .find(|row| row.core_id.as_deref() == Some(core_id.as_str()))
                            .map(|row| row.id)
                    })
                    .collect(),
            };
            if !preserve_empty_selection && !mapped.contains(&state.selected_layer) {
                mapped.push(state.selected_layer);
            }
            state.selected_layers = mapped;
            let primary_core = state
                .layers
                .iter()
                .find(|row| row.id == state.selected_layer)
                .and_then(|row| row.core_id.clone());
            if !state.selected_layers.is_empty() {
                state.paint_target_core_id = primary_core;
            } else if state
                .paint_target_core_id
                .as_deref()
                .is_none_or(|id| !layers.iter().any(|layer| layer.id == id))
            {
                state.paint_target_core_id = layers
                    .iter()
                    .find(|layer| matches!(layer.layer_type, LayerType::Raster))
                    .map(|layer| layer.id.clone());
            }
            state.multi_bounds = if state.selected_layers.len() > 1 {
                let mut bounds: Option<(f64, f64, f64, f64)> = None;
                for row in state
                    .layers
                    .iter()
                    .filter(|row| state.selected_layers.contains(&row.id))
                {
                    let Some(core_id) = row.core_id.as_deref() else {
                        continue;
                    };
                    let Some(layer) = layers.iter().find(|layer| layer.id == core_id) else {
                        continue;
                    };
                    let (frame_w, frame_h) = self::transform_geometry::layer_frame_size(layer);
                    let (x, y, w, h) =
                        self::transform_geometry::layer_aabb(&layer.transform, frame_w, frame_h);
                    bounds = Some(match bounds {
                        None => (x, y, w, h),
                        Some((bx, by, bw, bh)) => {
                            let min_x = bx.min(x);
                            let min_y = by.min(y);
                            let max_x = (bx + bw).max(x + w);
                            let max_y = (by + bh).max(y + h);
                            (min_x, min_y, max_x - min_x, max_y - min_y)
                        }
                    });
                }
                bounds
            } else {
                None
            };
            let projected = selected_core_for_props
                .as_deref()
                .and_then(|core_id| layers.iter().find(|layer| layer.id == core_id))
                .or_else(|| layers.first());
            if let Some(layer) = projected {
                state.layer_opacity = layer.opacity;
                state.layer_blend = crate::app::layers::blend_label(&layer.blend_mode).to_string();
                let adjustment = layer.basic_adjustment.clone().unwrap_or_default();
                state.adjustment_brightness = adjustment.brightness;
                state.adjustment_contrast = adjustment.contrast;
                state.adjustment_saturation = adjustment.saturation;
                state.active_layer_name = layer.name.clone();
                let (frame_w, frame_h) = self::transform_geometry::layer_frame_size(layer);
                state.active_layer_width = frame_w.round() as u32;
                state.active_layer_height = frame_h.round() as u32;
                state.active_layer_has_pixels = pixel_layers.contains(&layer.id);
                state.selected_layer_type = Some(
                    match layer.layer_type {
                        LayerType::Raster => "raster",
                        LayerType::Shape => "shape",
                        LayerType::Text => "text",
                        _ => "other",
                    }
                    .to_string(),
                );
                state.selected_text_color = layer
                    .text_data
                    .as_ref()
                    .and_then(|data| crate::palette::parse_hex(&data.color));
                state.selected_text_font_family = layer
                    .text_data
                    .as_ref()
                    .map(|data| data.font_family.clone());
                state.selected_shape = layer.shape_params.clone();
                state.selected_text_box_mode = layer
                    .text_data
                    .as_ref()
                    .map(|data| data.box_mode.clone())
                    .unwrap_or(photrez_core::document::layer_params::TextBoxMode::Point);
                if let Some(data) = layer.text_data.as_ref() {
                    state.selected_text_font_size = data.font_size;
                    state.selected_text_line_height = data.line_height;
                    state.selected_text_letter_spacing = data.letter_spacing;
                    state.selected_text_font_weight = data.font_weight;
                    state.selected_text_italic = matches!(
                        data.font_style,
                        photrez_core::document::layer_params::TextFontStyle::Italic
                    );
                    state.selected_text_align = data.align;
                    state.selected_text_underline = data.underline.unwrap_or(false);
                    state.selected_text_strikethrough = data.strikethrough.unwrap_or(false);
                    state.selected_text_uppercase = data.uppercase.unwrap_or(false);
                    state.selected_text_stroke_width = data.stroke.width;
                    state.selected_text_stroke_align = data
                        .stroke
                        .align
                        .unwrap_or(photrez_core::document::layer_params::TextStrokeAlign::Outside);
                    state.selected_text_stroke_color =
                        crate::palette::parse_hex(&data.stroke.color);
                }
            }
        });
        let text_layer_missing = {
            let state = self.state.read(cx);
            state.text_edit.as_ref().is_some_and(|session| {
                session.insert_index.is_none()
                    && !state
                        .layers
                        .iter()
                        .any(|row| row.core_id.as_deref() == Some(session.layer_id.as_str()))
            })
        };
        if text_layer_missing {
            self.discard_text_preview();
            self.state.update(cx, |state, _| state.text_edit = None);
        }
        if refresh_thumbs {
            self.refresh_layer_thumbs(&doc_id);
        }
    }

    #[cfg(test)]
    pub(crate) fn layer_thumb_stats_for_test(&self) -> (usize, usize) {
        let with_image = self
            .layer_thumbs
            .iter()
            .filter(|thumb| thumb.is_some())
            .count();
        (self.layer_thumbs.len(), with_image)
    }

    #[cfg(test)]
    pub(crate) fn layer_thumb_ptrs_for_test(&self) -> Vec<Option<usize>> {
        self.layer_thumbs
            .iter()
            .map(|thumb| thumb.as_ref().map(|arc| Arc::as_ptr(arc) as usize))
            .collect()
    }

    /// The axis-aligned multi-selection frame, using live previews while a
    /// group transform drag is active.
    pub(super) fn group_overlay_frame(&self, cx: &Context<Self>) -> Option<TransformFrame> {
        let doc_id = self.active_document.as_ref()?.doc_id.clone();
        let content = self
            .sessions
            .get(&doc_id)?
            .loaded_document()
            .content_snapshot();
        let state = self.state.read(cx);
        let selected_ids: Vec<String> = state
            .layers
            .iter()
            .filter(|row| state.selected_layers.contains(&row.id))
            .filter_map(|row| row.core_id.clone())
            .collect();
        if selected_ids.len() < 2 {
            return None;
        }
        let previews = self
            .group_transform_drag
            .as_ref()
            .map(|drag| drag.previews.clone())
            .unwrap_or_default();
        let mut min_x = f64::INFINITY;
        let mut min_y = f64::INFINITY;
        let mut max_x = f64::NEG_INFINITY;
        let mut max_y = f64::NEG_INFINITY;
        let mut transformable = false;
        for id in &selected_ids {
            let layer = content.layers.iter().find(|layer| &layer.id == id)?;
            if !layer.visible {
                continue;
            }
            transformable |= crate::app::transform_geometry::layer_can_transform(layer);
            let transform = previews
                .iter()
                .find(|(preview_id, _)| preview_id == id)
                .map(|(_, transform)| transform.clone())
                .unwrap_or_else(|| layer.transform.clone());
            let (frame_w, frame_h) = crate::app::transform_geometry::layer_frame_size(layer);
            let (x, y, w, h) =
                crate::app::transform_geometry::layer_aabb(&transform, frame_w, frame_h);
            min_x = min_x.min(x);
            min_y = min_y.min(y);
            max_x = max_x.max(x + w);
            max_y = max_y.max(y + h);
        }
        if !transformable {
            return None;
        }
        if !min_x.is_finite() || !min_y.is_finite() || max_x <= min_x || max_y <= min_y {
            return None;
        }
        let corners = [
            [min_x, min_y],
            [max_x, min_y],
            [max_x, max_y],
            [min_x, max_y],
        ];
        let mid_x = (min_x + max_x) / 2.0;
        let mid_y = (min_y + max_y) / 2.0;
        Some(TransformFrame {
            corners,
            handles: [
                corners[0],
                corners[1],
                corners[2],
                corners[3],
                [mid_x, min_y],
                [max_x, mid_y],
                [mid_x, max_y],
                [min_x, mid_y],
            ],
            handles_visible: [true; 8],
            show_pin: true,
        })
    }

    /// Drop cached thumbnails for `doc_id` and retire their GPU textures.
    pub(super) fn evict_layer_thumb_cache(&mut self, doc_id: &str) {
        let retired = &mut self.retired_textures;
        self.layer_thumb_cache
            .retain(|(cached_doc, _), (_, image)| {
                if cached_doc == doc_id {
                    if let Some(arc) = image.take() {
                        retired.push(arc);
                    }
                    false
                } else {
                    true
                }
            });
    }

    /// Rebuild 34x34 row thumbnails when a layer's epoch or shape params change.
    pub(super) fn refresh_layer_thumbs(&mut self, doc_id: &str) {
        let mut thumbs = Vec::new();
        let mut live_ids = std::collections::HashSet::new();
        if let Some(session) = self.sessions.get(doc_id) {
            let loaded = session.loaded_document();
            let content = loaded.content_snapshot();
            for layer in content.layers {
                let key = match layer.layer_type {
                    LayerType::Raster => loaded
                        .document
                        .get_layer(&layer.id)
                        .map(|canonical| LayerThumbKey::Raster(canonical.epoch()))
                        .unwrap_or(LayerThumbKey::Other),
                    LayerType::Shape => layer
                        .shape_params
                        .as_ref()
                        .and_then(|params| serde_json::to_vec(params).ok())
                        .map(LayerThumbKey::Shape)
                        .unwrap_or(LayerThumbKey::Other),
                    _ => LayerThumbKey::Other,
                };
                let cache_id = (doc_id.to_owned(), layer.id.clone());
                live_ids.insert(cache_id.clone());
                if let Some((cached_key, cached_image)) = self.layer_thumb_cache.get(&cache_id)
                    && *cached_key == key
                {
                    thumbs.push(cached_image.clone());
                    continue;
                }
                let image = match layer.layer_type {
                    LayerType::Raster => {
                        loaded.document.get_layer(&layer.id).and_then(|canonical| {
                            thumbnail_image_from_grid(
                                canonical.width,
                                canonical.height,
                                canonical.grid(),
                                34,
                            )
                        })
                    }
                    LayerType::Shape => layer
                        .shape_params
                        .as_ref()
                        .map(|params| thumbnail_shape_params(params, 34))
                        .and_then(|params| photrez_core::render::rasterize_shape_preview(&params))
                        .and_then(|(width, height, pixels)| {
                            crate::display::canvas_bridge::thumbnail_image_from_rgba(
                                width, height, &pixels, 34,
                            )
                        }),
                    _ => None,
                };
                if let Some((_, Some(old))) = self
                    .layer_thumb_cache
                    .insert(cache_id, (key, image.clone()))
                {
                    self.retired_textures.push(old);
                }
                thumbs.push(image);
            }
        }
        let retired = &mut self.retired_textures;
        self.layer_thumb_cache.retain(|cache_id, (_, image)| {
            if cache_id.0 == doc_id && !live_ids.contains(cache_id) {
                if let Some(arc) = image.take() {
                    retired.push(arc);
                }
                false
            } else {
                true
            }
        });
        self.layer_thumbs = thumbs;
    }
}

/// Cache key distinguishing thumbnail inputs for one layer.
#[derive(Clone, PartialEq, Eq)]
pub(super) enum LayerThumbKey {
    Raster(u64),
    Shape(Vec<u8>),
    Other,
}

/// Cached layer thumbnails keyed by `(doc_id, layer_id)`.
pub(super) type LayerThumbCache =
    HashMap<(String, String), (LayerThumbKey, Option<Arc<RenderImage>>)>;

/// Scale a shape to a thumbnail-sized raster so a huge shape allocates little.
fn thumbnail_shape_params(
    params: &photrez_core::document::layer_params::ShapeParams,
    edge: u32,
) -> photrez_core::document::layer_params::ShapeParams {
    let longest = params.width.max(params.height);
    if longest <= f64::from(edge) || longest <= 0.0 {
        return params.clone();
    }
    let scale = f64::from(edge) / longest;
    let mut scaled = params.clone();
    scaled.width = (params.width * scale).max(1.0);
    scaled.height = (params.height * scale).max(1.0);
    scaled.radius = params.radius * scale;
    scaled.stroke.width = (params.stroke.width * scale).max(1.0);
    if let Some(gradient) = scaled.fill.gradient.as_mut() {
        gradient.start = [gradient.start[0] * scale, gradient.start[1] * scale];
        gradient.end = [gradient.end[0] * scale, gradient.end[1] * scale];
        gradient.radius *= scale;
    }
    scaled
}

#[cfg(test)]
mod tests {
    use super::thumbnail_shape_params;
    use photrez_core::document::layer_params::{ShapeParams, ShapeStroke};

    #[test]
    fn a_huge_shape_is_rasterized_at_thumbnail_scale() {
        use photrez_core::document::layer_params::{ShapeFill, ShapeFillKind, ShapeGradient};

        let params = ShapeParams {
            width: 4000.0,
            height: 2000.0,
            radius: 100.0,
            fill: ShapeFill {
                kind: ShapeFillKind::Gradient,
                gradient: Some(ShapeGradient {
                    start: [0.0, 0.0],
                    end: [4000.0, 2000.0],
                    radius: 1000.0,
                    ..Default::default()
                }),
                ..Default::default()
            },
            stroke: ShapeStroke {
                width: 80.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let scaled = thumbnail_shape_params(&params, 34);
        assert!(
            scaled.width.max(scaled.height) <= 34.0,
            "the raster is bounded: {scaled:?}"
        );
        assert!(scaled.radius <= 1.0);
        assert!(scaled.stroke.width < 2.0);
        let gradient = scaled.fill.gradient.expect("the gradient survives");
        assert!(
            gradient.end[0] <= 34.0 && gradient.end[1] <= 17.0,
            "the gradient geometry scales with the shape: {gradient:?}"
        );
        assert!(gradient.radius <= 8.5);

        let small = ShapeParams {
            width: 20.0,
            height: 10.0,
            ..Default::default()
        };
        assert_eq!(
            thumbnail_shape_params(&small, 34),
            small,
            "small shapes keep their geometry"
        );
    }
}
