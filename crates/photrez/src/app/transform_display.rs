//! Live transform preview pushed onto the canvas.
//! Nothing here writes canonical content or history.

use gpui_kit::Context;
use photrez_core::document::content::{LayerType, PtzDocumentContent, Transform2D};
use photrez_core::render::compositor::{
    CompositeError, CompositeRegion, CompositedRegionRgba, CompositedRgba,
};

use super::App;
use super::slider::PreviewInput;
use super::transform_move::{GroupMember, LayerBounds};

enum TransformPreviewComposite {
    Region(CompositedRegionRgba),
    Full(CompositedRgba),
}

fn layer_damage_bounds(
    previous: &Transform2D,
    next: &Transform2D,
    width: f64,
    height: f64,
) -> Option<LayerBounds> {
    let (old_x, old_y, old_w, old_h) =
        crate::app::transform_geometry::layer_aabb(previous, width, height);
    let (new_x, new_y, new_w, new_h) =
        crate::app::transform_geometry::layer_aabb(next, width, height);
    let left = old_x.min(new_x);
    let top = old_y.min(new_y);
    let right = (old_x + old_w).max(new_x + new_w);
    let bottom = (old_y + old_h).max(new_y + new_h);
    if ![left, top, right, bottom].into_iter().all(f64::is_finite) || right <= left || bottom <= top
    {
        return None;
    }
    Some((left, top, right - left, bottom - top))
}

fn merge_damage_bounds(bounds: &mut Option<LayerBounds>, next: LayerBounds) {
    *bounds = Some(match *bounds {
        Some((x, y, width, height)) => {
            let left = x.min(next.0);
            let top = y.min(next.1);
            let right = (x + width).max(next.0 + next.2);
            let bottom = (y + height).max(next.1 + next.3);
            (left, top, right - left, bottom - top)
        }
        None => next,
    });
}

fn damage_region(bounds: LayerBounds) -> Option<photrez_core::render::compositor::CompositeRegion> {
    let (x, y, width, height) = bounds;
    let right = x + width;
    let bottom = y + height;
    if ![x, y, right, bottom].into_iter().all(f64::is_finite) {
        return None;
    }
    let x = (x.floor() - 1.0).max(0.0) as u32;
    let y = (y.floor() - 1.0).max(0.0) as u32;
    let right = (right.ceil() + 1.0).max(f64::from(x)) as u32;
    let bottom = (bottom.ceil() + 1.0).max(f64::from(y)) as u32;
    Some(photrez_core::render::compositor::CompositeRegion {
        x,
        y,
        width: right.saturating_sub(x),
        height: bottom.saturating_sub(y),
    })
}

impl App {
    /// Show the single-layer preview at display scale, falling back to a
    /// full-resolution composite.
    pub(super) fn preview_transform_single(
        &mut self,
        layer_id: &str,
        base_transform: &Transform2D,
        transform: &Transform2D,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        // The GPU viewport draws the previewed transform from its own frame.
        if self.gpu_viewport.healthy() {
            return Ok(());
        }
        let (doc_id, content, region) =
            self.preview_plan_single(layer_id, base_transform, transform)?;
        if self.install_transform_preview(&doc_id, content.clone(), region, cx) {
            return Ok(());
        }
        let loaded = self
            .sessions
            .get(&doc_id)
            .ok_or_else(|| "active session is missing".to_string())?
            .loaded_document();
        let composite =
            composite_preview(&content, &loaded.document, region).map_err(|e| e.to_string())?;
        self.install_preview_composite(composite, cx)
    }

    /// Show the multi-layer preview at display scale, falling back to a
    /// full-resolution composite.
    pub(super) fn preview_transform_group(
        &mut self,
        starts: &[GroupMember],
        previews: &[(String, Transform2D)],
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        // The GPU viewport draws the previewed transforms from its own frame.
        if self.gpu_viewport.healthy() {
            return Ok(());
        }
        let (doc_id, content, region) = self.preview_plan_group(starts, previews)?;
        if self.install_transform_preview(&doc_id, content.clone(), region, cx) {
            return Ok(());
        }
        let loaded = self
            .sessions
            .get(&doc_id)
            .ok_or_else(|| "active session is missing".to_string())?
            .loaded_document();
        let composite =
            composite_preview(&content, &loaded.document, region).map_err(|e| e.to_string())?;
        self.install_preview_composite(composite, cx)
    }

    fn install_preview_composite(
        &mut self,
        composite: TransformPreviewComposite,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        match composite {
            TransformPreviewComposite::Region(composite) => {
                if self.display_region_composite(composite, cx) {
                    return Ok(());
                }
                Err("preview region could not be installed".to_string())
            }
            TransformPreviewComposite::Full(composite) => {
                self.display_composite(composite.width, composite.height, composite.pixels, cx)
            }
        }
    }

    fn preview_plan_single(
        &self,
        layer_id: &str,
        base_transform: &Transform2D,
        transform: &Transform2D,
    ) -> Result<(String, PtzDocumentContent, Option<CompositeRegion>), String> {
        let (doc_id, mut content) = self.active_content()?;
        let layer = content
            .layers
            .iter_mut()
            .find(|layer| layer.id == layer_id)
            .ok_or_else(|| "the transformed layer is missing".to_string())?;
        let old_transform = layer.transform.clone();
        let frame_size = super::transform_geometry::layer_frame_size(layer);
        let damage = matches!(layer.layer_type, LayerType::Raster)
            .then(|| layer_damage_bounds(base_transform, transform, layer.width, layer.height))
            .flatten();
        layer.transform = transform.clone();
        if let Some(mask) = layer.mask.as_mut() {
            photrez_core::apply_linked_mask_transform_delta(
                &old_transform,
                &layer.transform,
                frame_size,
                mask,
            );
        }
        let region = damage.and_then(damage_region);
        Ok((doc_id, content, region))
    }

    fn preview_plan_group(
        &self,
        starts: &[GroupMember],
        previews: &[(String, Transform2D)],
    ) -> Result<(String, PtzDocumentContent, Option<CompositeRegion>), String> {
        let (doc_id, mut content) = self.active_content()?;
        let mut damage = None;
        let mut can_update_region = starts.len() == previews.len();
        for (index, (id, transform)) in previews.iter().enumerate() {
            let Some(layer) = content.layers.iter_mut().find(|layer| &layer.id == id) else {
                can_update_region = false;
                continue;
            };
            let base_transform = match starts.get(index) {
                Some(member) if &member.id == id => &member.start,
                _ => {
                    can_update_region = false;
                    &layer.transform
                }
            };
            if matches!(layer.layer_type, LayerType::Raster) {
                if let Some(bounds) =
                    layer_damage_bounds(base_transform, transform, layer.width, layer.height)
                {
                    merge_damage_bounds(&mut damage, bounds);
                } else {
                    can_update_region = false;
                }
            } else {
                can_update_region = false;
            }
            let old_transform = layer.transform.clone();
            let frame_size = super::transform_geometry::layer_frame_size(layer);
            layer.transform = transform.clone();
            if let Some(mask) = layer.mask.as_mut() {
                photrez_core::apply_linked_mask_transform_delta(
                    &old_transform,
                    &layer.transform,
                    frame_size,
                    mask,
                );
            }
        }
        let region = if can_update_region {
            damage.and_then(damage_region)
        } else {
            None
        };
        Ok((doc_id, content, region))
    }

    /// Build the per-drag display-resolution layer stack from the shared
    /// epoch-keyed cache; returns `None` when a non-raster layer forces the
    /// synchronous path.
    fn transform_preview_input(&mut self, doc_id: &str) -> Option<(f64, PreviewInput)> {
        let (scale, layer_ids) = {
            let session = self.sessions.get(doc_id)?;
            let loaded = session.loaded_document();
            let snapshot = loaded.content_snapshot();
            if snapshot
                .layers
                .iter()
                .any(|layer| layer.layer_type != LayerType::Raster)
            {
                return None;
            }
            let doc_w = snapshot.width.round().max(1.0) as u32;
            let doc_h = snapshot.height.round().max(1.0) as u32;
            let scale = crate::app::canvas_input::display_scale(
                &self.canvas_bounds,
                (doc_w, doc_h),
                self.active_camera(),
            )
            .clamp(0.01, 1.0);
            (
                scale,
                snapshot
                    .layers
                    .iter()
                    .map(|layer| layer.id.clone())
                    .collect::<Vec<_>>(),
            )
        };
        let mut layers = Vec::with_capacity(layer_ids.len());
        let mut masks = Vec::new();
        for layer_id in layer_ids {
            let session = self.sessions.get(doc_id)?;
            let loaded = session.loaded_document();
            let layer = loaded.document.get_layer(&layer_id)?;
            if let Some(mask) = loaded.document.get_mask(&layer_id) {
                masks.push((layer_id.clone(), mask.current_state()));
            }
            let epoch = layer.epoch();
            let (scaled_w, scaled_h, bytes) = crate::app::viewport_cache::cached_layer(
                &mut self.viewport_cache,
                doc_id,
                &layer_id,
                epoch,
                layer,
                scale,
            )?;
            layers.push((layer_id, scaled_w, scaled_h, bytes));
        }
        Some((scale, PreviewInput { layers, masks }))
    }

    /// Paint one drag frame at display scale: `content` and `region` are
    /// document-space and the result fills the same document-space rectangle.
    /// Returns false when the display stack cannot be built.
    pub(super) fn install_transform_preview(
        &mut self,
        doc_id: &str,
        content: PtzDocumentContent,
        region: Option<CompositeRegion>,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(region) = region else {
            return false;
        };
        let Some((scale, input)) = self.transform_preview_input(doc_id) else {
            return false;
        };
        // The damage rectangle can run past the document when a layer is
        // dragged off the edge. Clip in document space so the scaled image and
        // its destination rectangle describe the same area.
        let Some((canvas_w, canvas_h)) = self
            .active_document
            .as_ref()
            .map(|active| active.canvas.dimensions())
        else {
            return false;
        };
        let right = (region.x + region.width).min(canvas_w);
        let bottom = (region.y + region.height).min(canvas_h);
        let dest = CompositeRegion {
            x: region.x.min(canvas_w),
            y: region.y.min(canvas_h),
            width: right.saturating_sub(region.x.min(canvas_w)),
            height: bottom.saturating_sub(region.y.min(canvas_h)),
        };
        if dest.width == 0 || dest.height == 0 {
            return true;
        }
        let mut scaled_content = content;
        let scaled_bounds = scale_content(&mut scaled_content, scale);
        let scaled_region = scale_region(dest, scale, scaled_bounds);
        // A nonempty destination that collapses below one preview pixel has
        // no patch to show; let the full-resolution fallback draw it.
        if scaled_region.width == 0 || scaled_region.height == 0 {
            return false;
        }
        let composite = match composite_preview(&scaled_content, &input, Some(scaled_region)) {
            Ok(TransformPreviewComposite::Region(composite)) => composite,
            _ => return false,
        };
        // A compositor-clipped region no longer matches `dest`; refuse rather
        // than stretch one area over another.
        if composite.region != scaled_region {
            return false;
        }
        self.display_scaled_preview_patch(dest, &composite, cx)
    }

    /// Drop pushed patches so the next drag repaints; the downsampled layer
    /// buffers stay in the viewport cache for the next gesture.
    pub(super) fn invalidate_transform_preview(&mut self) {
        if let Some(active) = self.active_document.as_mut() {
            let retired = active.canvas.discard_preview_patches();
            self.retired_textures.extend(retired);
        }
    }

    fn display_region_composite(
        &mut self,
        composite: photrez_core::render::compositor::CompositedRegionRgba,
        cx: &mut Context<Self>,
    ) -> bool {
        let width = composite.document_width;
        let height = composite.document_height;
        let region = composite.region;
        let Some(active) = self.active_document.as_mut() else {
            return false;
        };
        let tile_size = active.canvas.tile_size().max(1);
        let expected_tiles =
            width.div_ceil(tile_size) as usize * height.div_ceil(tile_size) as usize;
        if active.canvas.dimensions() != (width, height)
            || active.canvas.tile_count() != expected_tiles
        {
            return false;
        }
        if region.width == 0 || region.height == 0 {
            return true;
        }
        let Some(expected_bytes) = (region.width as usize)
            .checked_mul(region.height as usize)
            .and_then(|length| length.checked_mul(4))
        else {
            return false;
        };
        if composite.pixels.len() != expected_bytes {
            return false;
        }
        let Ok(retired) = active.canvas.replace_preview_patch(
            region.x,
            region.y,
            region.width,
            region.height,
            &composite.pixels,
        ) else {
            return false;
        };
        self.retired_textures.extend(retired);
        cx.notify();
        true
    }

    /// Push a display-scale preview into its document-space rectangle. The
    /// canvas is never resized here: the display maps document rectangles to
    /// the page, so a resized canvas would move every layer.
    fn display_scaled_preview_patch(
        &mut self,
        dest: CompositeRegion,
        composite: &CompositedRegionRgba,
        cx: &mut Context<Self>,
    ) -> bool {
        if dest.width == 0 || dest.height == 0 {
            return true;
        }
        let image_w = composite.region.width;
        let image_h = composite.region.height;
        if image_w == 0 || image_h == 0 {
            return true;
        }
        let expected = (image_w as usize)
            .checked_mul(image_h as usize)
            .and_then(|length| length.checked_mul(4));
        if expected != Some(composite.pixels.len()) {
            return false;
        }
        let Some(active) = self.active_document.as_mut() else {
            return false;
        };
        let (canvas_w, canvas_h) = active.canvas.dimensions();
        if dest.x + dest.width > canvas_w || dest.y + dest.height > canvas_h {
            return false;
        }
        let retired = active.canvas.discard_preview_patches();
        let pushed = active.canvas.push_scaled_patch(
            dest.x,
            dest.y,
            dest.width,
            dest.height,
            image_w,
            image_h,
            &composite.pixels,
        );
        self.retired_textures.extend(retired);
        if pushed.is_err() {
            return false;
        }
        cx.notify();
        true
    }

    fn display_composite(
        &mut self,
        width: u32,
        height: u32,
        pixels: Vec<u8>,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let canvas = crate::display::canvas_bridge::CanvasImage::from_rgba(width, height, pixels)
            .map_err(|error| format!("{error:?}"))?;
        if let Some(active) = self.active_document.as_mut() {
            let retired = std::mem::replace(&mut active.canvas, canvas);
            self.retired_textures.extend(retired.into_textures());
        }
        cx.notify();
        Ok(())
    }
}

/// Pure composite of the override-applied content: the damaged region when
/// known, otherwise the whole document.
fn composite_preview(
    content: &PtzDocumentContent,
    input: &dyn photrez_core::render::RenderInput,
    region: Option<CompositeRegion>,
) -> Result<TransformPreviewComposite, CompositeError> {
    if let Some(region) = region {
        let composite =
            photrez_core::render::compositor::composite_layers_in_region_with_font_data(
                content,
                input,
                Some(crate::INTER),
                region,
            )?;
        return Ok(TransformPreviewComposite::Region(composite));
    }
    let composite = photrez_core::render::compositor::composite_layers_with_font_data(
        content,
        input,
        Some(crate::INTER),
    )?;
    Ok(TransformPreviewComposite::Full(composite))
}

/// Scale document size and layer origins into preview space; per-layer scale
/// factors stay put because `width`/`height` already carry the scaled pixel size.
///
/// The compositor rejects a fractional document or layer dimension, and the
/// cached preview buffers were downsampled to rounded sizes, so every dimension
/// is rounded here with the same rule. The integer document size is returned
/// for the region clamp.
fn scale_content(content: &mut PtzDocumentContent, scale: f64) -> (u32, u32) {
    let scaled = |value: f64| {
        if value <= 0.0 {
            0.0
        } else {
            (value * scale).round().max(1.0)
        }
    };
    if (scale - 1.0).abs() >= f64::EPSILON {
        content.width = scaled(content.width);
        content.height = scaled(content.height);
        for layer in &mut content.layers {
            let exact_width = layer.width * scale;
            let exact_height = layer.height * scale;
            layer.width = scaled(layer.width);
            layer.height = scaled(layer.height);
            // The preview buffer is the rounded size, so compensate the
            // layer's own scale; otherwise a tiny layer drawn at a large
            // transform scale renders at the unrounded size.
            if layer.width > 0.0 && exact_width > 0.0 {
                layer.transform.scale_x *= exact_width / layer.width;
            }
            if layer.height > 0.0 && exact_height > 0.0 {
                layer.transform.scale_y *= exact_height / layer.height;
            }
            layer.transform.x *= scale;
            layer.transform.y *= scale;
            if let Some(mask) = layer.mask.as_mut() {
                mask.transform.x *= scale;
                mask.transform.y *= scale;
                mask.transform.scale_x *= scale;
                mask.transform.scale_y *= scale;
            }
        }
    }
    (content.width as u32, content.height as u32)
}

/// Map a document-space region into preview space, clamped to the scaled
/// document so the compositor cannot clip it into a different rectangle.
fn scale_region(region: CompositeRegion, scale: f64, bounds: (u32, u32)) -> CompositeRegion {
    let x = ((f64::from(region.x) * scale).floor().max(0.0) as u32).min(bounds.0);
    let y = ((f64::from(region.y) * scale).floor().max(0.0) as u32).min(bounds.1);
    let right = ((f64::from(region.x + region.width) * scale).ceil() as u32).min(bounds.0);
    let bottom = ((f64::from(region.y + region.height) * scale).ceil() as u32).min(bounds.1);
    CompositeRegion {
        x,
        y,
        width: right.saturating_sub(x),
        height: bottom.saturating_sub(y),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use photrez_core::document::content::{BlendMode, PtzLayer};

    fn preview_content(width: f64, height: f64) -> PtzDocumentContent {
        PtzDocumentContent {
            id: "preview".to_owned(),
            name: "Preview".to_owned(),
            width,
            height,
            layers: vec![PtzLayer {
                id: "layer".to_owned(),
                name: "Layer".to_owned(),
                layer_type: LayerType::Raster,
                visible: true,
                opacity: 1.0,
                locked: false,
                is_background: None,
                lock_transparency: None,
                lock_position: None,
                lock_rotation: None,
                has_adjustments: None,
                basic_adjustment: None,
                resource_id: None,
                blend_mode: BlendMode::Normal,
                transform: Transform2D {
                    x: 10.0,
                    y: 20.0,
                    scale_x: 1.0,
                    scale_y: 1.0,
                    rotation: 0.0,
                    flip_h: false,
                    flip_v: false,
                },
                width,
                height,
                shape_params: None,
                text_data: None,
                mask: None,
                clipping_mask: None,
            }],
            selection: None,
        }
    }

    /// The compositor refuses a fractional dimension, and the cached preview
    /// buffers hold rounded sizes, so a fractional display scale must round the
    /// document and every layer to whole pixels.
    #[test]
    fn scale_content_rounds_every_dimension_to_whole_pixels() {
        let scale = 0.3333;
        let mut content = preview_content(1000.0, 500.0);
        let bounds = scale_content(&mut content, scale);
        assert_eq!(bounds, (333, 167));
        assert_eq!(content.width, 333.0);
        assert_eq!(content.height, 167.0);
        assert_eq!(content.width.fract(), 0.0);
        assert_eq!(content.height.fract(), 0.0);
        assert_eq!(content.layers[0].width, 333.0);
        assert_eq!(content.layers[0].height, 167.0);
        assert_eq!(content.layers[0].transform.x, 10.0 * scale);
        assert_eq!(content.layers[0].transform.y, 20.0 * scale);
    }

    /// A 1x1 layer with a 100x transform scale must still draw 50x50 at a 0.5
    /// preview scale; the rounded 1x1 buffer would otherwise keep the full
    /// transform and draw 100x100.
    #[test]
    fn scale_content_compensates_the_rounded_buffer_size() {
        let mut content = preview_content(1.0, 1.0);
        content.layers[0].transform.scale_x = 100.0;
        content.layers[0].transform.scale_y = 100.0;
        scale_content(&mut content, 0.5);
        assert_eq!(content.layers[0].width, 1.0);
        assert_eq!(content.layers[0].transform.scale_x, 50.0);
        assert_eq!(content.layers[0].transform.scale_y, 50.0);
    }

    /// A preview region can run one pixel past the rounded page; the compositor
    /// would clip it into a different rectangle, so the region is clamped to
    /// the scaled document here.
    #[test]
    fn scale_region_stays_inside_the_scaled_document() {
        let region = CompositeRegion {
            x: 0,
            y: 0,
            width: 1001,
            height: 301,
        };
        let scaled = scale_region(region, 0.3, (300, 90));
        assert_eq!(scaled.x + scaled.width, 300);
        assert_eq!(scaled.y + scaled.height, 90);
        let inside = CompositeRegion {
            x: 10,
            y: 20,
            width: 30,
            height: 40,
        };
        assert_eq!(
            scale_region(inside, 0.5, (500, 250)),
            CompositeRegion {
                x: 5,
                y: 10,
                width: 15,
                height: 20,
            }
        );
        let collapsed = scale_region(
            CompositeRegion {
                x: 10,
                y: 10,
                width: 5,
                height: 5,
            },
            0.3,
            (3, 3),
        );
        assert_eq!((collapsed.width, collapsed.height), (0, 0));
    }
}
