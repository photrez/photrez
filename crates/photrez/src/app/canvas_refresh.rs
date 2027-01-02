use std::sync::Arc;

use gpui_kit::{AppContext, Context};
use photrez_core::document::content::{LayerType, PtzDocumentContent, Transform2D};
use photrez_core::protocol::Command;

use super::App;
use crate::display::canvas_bridge::{Camera, CanvasImage, NavigatorPreview, image_from_rgba};

pub(super) struct ProjectionCache {
    doc_id: String,
    version: u64,
    content: PtzDocumentContent,
    input: Arc<ProjectionInput>,
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct ProjectionKey {
    doc_id: String,
    version: u64,
    bounds: (u32, u32),
    camera: (u32, u32, u32),
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct CropPreviewKey {
    doc_id: String,
    version: u64,
    cache_generation: u64,
    viewport: (f32, f32),
    window_scale: u32,
    camera: (u32, u32, u32),
    frame: Option<[u64; 4]>,
    offset: [u64; 2],
    rotation: u64,
}

impl CropPreviewKey {
    /// The projection inputs; a newer crop frame reuses the same base image.
    fn same_projection(&self, other: &Self) -> bool {
        self.doc_id == other.doc_id
            && self.version == other.version
            && self.cache_generation == other.cache_generation
            && self.viewport == other.viewport
            && self.window_scale == other.window_scale
            && self.camera == other.camera
    }
}

#[derive(Clone, Copy)]
struct CropPreviewTransform {
    frame: Option<[f64; 4]>,
    offset: (f64, f64),
    rotation: f64,
}

impl From<crate::crop_geometry::CropSnapshot> for CropPreviewTransform {
    fn from(crop: crate::crop_geometry::CropSnapshot) -> Self {
        Self {
            frame: Some(crop.frame),
            offset: crop.offset,
            rotation: crop.rotation,
        }
    }
}

/// One raster layer's immutable state; a cache keeps the same shared `Arc`
/// while the layer's pixel epoch is unchanged, so metadata edits never copy
/// pixels on the window thread.
pub(crate) struct ProjectionLayer {
    pub(crate) id: String,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) epoch: u64,
    pub(crate) state: Arc<photrez_core::raster::state_node::StateNode>,
}

pub(crate) struct ProjectionInput {
    pub(crate) layers: Vec<ProjectionLayer>,
    pub(crate) masks: Vec<(String, Arc<photrez_core::raster::mask::MaskStateNode>)>,
}

impl ProjectionCache {
    /// Unique tile bytes held by the cached layer states.
    pub(super) fn bytes(&self) -> u64 {
        let mut seen = std::collections::HashSet::new();
        let mut bytes = 0u64;
        for layer in &self.input.layers {
            for ty in 0..layer.state.grid.tiles_h() {
                for tx in 0..layer.state.grid.tiles_w() {
                    let Some(block) = layer.state.grid.tile_block(tx, ty) else {
                        continue;
                    };
                    if seen.insert(block.id()) {
                        bytes += block.lod0().len() as u64;
                    }
                }
            }
        }
        let mut seen_masks = std::collections::HashSet::new();
        for (_, mask) in &self.input.masks {
            for ty in 0..mask.grid.tiles_h() {
                for tx in 0..mask.grid.tiles_w() {
                    let Some(block) = mask.grid.tile_block(tx, ty) else {
                        continue;
                    };
                    if seen_masks.insert(block.id()) {
                        bytes += block.bytes().len() as u64;
                    }
                }
            }
        }
        bytes
    }
}

impl photrez_core::render::RenderInput for ProjectionInput {
    fn layer_pixels(&self, _layer_id: &str) -> Option<photrez_core::render::RenderLayerPixels<'_>> {
        None
    }

    fn layer_tiles(&self, layer_id: &str) -> Option<photrez_core::render::RenderLayerTiles<'_>> {
        let layer = self.layers.iter().find(|layer| layer.id == layer_id)?;
        Some(photrez_core::render::RenderLayerTiles {
            width: layer.width,
            height: layer.height,
            grid: &layer.state.grid,
            lod: 0,
        })
    }

    fn layer_mask(&self, layer_id: &str) -> Option<photrez_core::render::RenderLayerMask<'_>> {
        let (_, mask) = self.masks.iter().find(|(id, _)| id == layer_id)?;
        Some(photrez_core::render::RenderLayerMask { grid: &mask.grid })
    }
}

/// One projection's read of the cached layer states at a display mip level.
/// LOD 0 is the canonical bytes, so an exact render wraps the input unchanged.
pub(crate) struct LodProjectionInput<'a> {
    pub(crate) inner: &'a ProjectionInput,
    /// Layers that project from a mip, with their chosen level. A layer not
    /// listed reads LOD 0.
    pub(crate) lods: &'a [(String, u32)],
}

impl photrez_core::render::RenderInput for LodProjectionInput<'_> {
    fn layer_pixels(&self, _layer_id: &str) -> Option<photrez_core::render::RenderLayerPixels<'_>> {
        None
    }

    fn layer_tiles(&self, layer_id: &str) -> Option<photrez_core::render::RenderLayerTiles<'_>> {
        let layer = self
            .inner
            .layers
            .iter()
            .find(|layer| layer.id == layer_id)?;
        let lod = self
            .lods
            .iter()
            .find(|(id, _)| id == layer_id)
            .map_or(0, |(_, lod)| *lod);
        let grid = &layer.state.grid;
        Some(photrez_core::render::RenderLayerTiles {
            width: grid.mip_width(lod),
            height: grid.mip_height(lod),
            grid,
            lod,
        })
    }

    fn layer_mask(&self, layer_id: &str) -> Option<photrez_core::render::RenderLayerMask<'_>> {
        self.inner.layer_mask(layer_id)
    }
}

/// The mip level for one raster layer in a projection. It follows the layer's
/// own source-to-output scale, so a layer already at 1:1 keeps LOD 0, and it is
/// never coarser than the viewport level. A 1:1 projection (viewport LOD 0)
/// never samples mips. A layer with a live adjustment stays on LOD 0: the
/// adjustment is applied after the sample, so averaging first changes its result.
fn projection_layer_lod(
    viewport_lod: u32,
    scaled_scale_x: f64,
    scaled_scale_y: f64,
    adjusted: bool,
) -> u32 {
    if viewport_lod == 0 || adjusted {
        return 0;
    }
    let effective = scaled_scale_x.abs().max(scaled_scale_y.abs());
    crate::input_policy::preview_lod_for_scale(effective).min(viewport_lod)
}

/// Scale layer placement to display size and pick each layer's mip level.
/// A layer that samples a mip keeps its document rectangle by growing the
/// transform scale and adopting the mip dimensions.
pub(crate) fn scale_content_to_display(
    content: &mut PtzDocumentContent,
    input: &ProjectionInput,
    scale_x: f64,
    scale_y: f64,
) -> Vec<(String, u32)> {
    let viewport_lod = crate::input_policy::preview_lod_for_scale(scale_x.max(scale_y));
    let mut layer_lods: Vec<(String, u32)> = Vec::new();
    for layer in &mut content.layers {
        layer.transform.x *= scale_x;
        layer.transform.y *= scale_y;
        layer.transform.scale_x *= scale_x;
        layer.transform.scale_y *= scale_y;
        if let Some(mask) = layer.mask.as_mut() {
            mask.transform.x *= scale_x;
            mask.transform.y *= scale_y;
            mask.transform.scale_x *= scale_x;
            mask.transform.scale_y *= scale_y;
        }
        if !layer.width.is_finite() || !layer.height.is_finite() {
            continue;
        }
        let Some(source) = input.layers.iter().find(|source| source.id == layer.id) else {
            continue;
        };
        let adjusted = layer.basic_adjustment.as_ref().is_some_and(|adjustment| {
            adjustment.brightness != 0.0
                || adjustment.contrast != 0.0
                || adjustment.saturation != 0.0
        });
        let lod = projection_layer_lod(
            viewport_lod,
            layer.transform.scale_x,
            layer.transform.scale_y,
            adjusted,
        );
        let (mip_w, mip_h) = (
            source.state.grid.mip_width(lod),
            source.state.grid.mip_height(lod),
        );
        if lod == 0 || mip_w == 0 || mip_h == 0 || layer.width <= 0.0 || layer.height <= 0.0 {
            continue;
        }
        layer.transform.scale_x *= layer.width / f64::from(mip_w);
        layer.transform.scale_y *= layer.height / f64::from(mip_h);
        layer.width = f64::from(mip_w);
        layer.height = f64::from(mip_h);
        layer_lods.push((layer.id.clone(), lod));
    }
    layer_lods
}

/// At this size a full composite and tile rebuild no longer belong on the window
/// thread; smaller documents keep the synchronous seam so their edits paint in the
/// same frame.
const LARGE_CANVAS_PIXELS: u64 = 2_500_000;

/// The region path composites on the window thread. The multi-core compositor
/// measures about 3.3 ms per megapixel, so 4.5 MP stays near 15 ms before the
/// tile copy; a larger edit takes the projection path instead.
const MAX_REGION_REFRESH_PIXELS: u64 = 4_500_000;

/// A command that advances the document version without changing pixels
/// (selection, rename, lock) must replace an in-flight refresh instead of
/// letting its completion discard itself as stale.
fn unchanged_pixels_replace_pending_refresh(pixels_unchanged: bool, active: bool) -> bool {
    pixels_unchanged && active
}

fn region_refresh_fits(region_area: u64) -> bool {
    region_area <= MAX_REGION_REFRESH_PIXELS
}

/// The document-space AABB of one layer-space rectangle, using the same
/// placement math the compositor samples with.
fn layer_rect_aabb(
    transform: &Transform2D,
    layer_width: f64,
    layer_height: f64,
    rect: (f64, f64, f64, f64),
) -> Option<(f64, f64, f64, f64)> {
    let sx = transform.scale_x * if transform.flip_h { -1.0 } else { 1.0 };
    let sy = transform.scale_y * if transform.flip_v { -1.0 } else { 1.0 };
    if sx == 0.0 || sy == 0.0 {
        return None;
    }
    let cx = transform.x + (layer_width * transform.scale_x.abs()) / 2.0;
    let cy = transform.y + (layer_height * transform.scale_y.abs()) / 2.0;
    let theta = transform.rotation.to_radians();
    let (cos, sin) = (theta.cos(), theta.sin());
    let (x, y, width, height) = rect;
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for (corner_x, corner_y) in [
        (x, y),
        (x + width, y),
        (x, y + height),
        (x + width, y + height),
    ] {
        let local_x = (corner_x - layer_width / 2.0) * sx;
        let local_y = (corner_y - layer_height / 2.0) * sy;
        let mapped_x = cx + local_x * cos - local_y * sin;
        let mapped_y = cy + local_x * sin + local_y * cos;
        min_x = min_x.min(mapped_x);
        min_y = min_y.min(mapped_y);
        max_x = max_x.max(mapped_x);
        max_y = max_y.max(mapped_y);
    }
    [min_x, min_y, max_x, max_y]
        .into_iter()
        .all(f64::is_finite)
        .then_some((min_x, min_y, max_x - min_x, max_y - min_y))
}

/// The document-space AABB of one layer's changed tiles plus a layer-pixel margin.
fn tile_patch_bounds(
    transform: &Transform2D,
    layer_width: f64,
    layer_height: f64,
    patches: &[photrez_core::raster::tile::TilePatch],
    margin: f64,
) -> Option<(f64, f64, f64, f64)> {
    let mut bounds: Option<(f64, f64, f64, f64)> = None;
    for patch in patches {
        let patch_right = patch.x.checked_add(patch.w as i64)?;
        let patch_bottom = patch.y.checked_add(patch.h as i64)?;
        let left = (patch.x as f64 - margin).clamp(0.0, layer_width);
        let top = (patch.y as f64 - margin).clamp(0.0, layer_height);
        let right = (patch_right as f64 + margin).clamp(0.0, layer_width);
        let bottom = (patch_bottom as f64 + margin).clamp(0.0, layer_height);
        let mapped = layer_rect_aabb(
            transform,
            layer_width,
            layer_height,
            (left, top, right - left, bottom - top),
        )?;
        let mapped_right = mapped.0 + mapped.2;
        let mapped_bottom = mapped.1 + mapped.3;
        bounds = Some(match bounds {
            None => (mapped.0, mapped.1, mapped_right, mapped_bottom),
            Some((left, top, old_right, old_bottom)) => (
                left.min(mapped.0),
                top.min(mapped.1),
                old_right.max(mapped_right),
                old_bottom.max(mapped_bottom),
            ),
        });
    }
    bounds
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct CropPreviewSourcePlan {
    effective_scale: f64,
    scaled_width: f64,
    scaled_height: f64,
    scale_x: f64,
    scale_y: f64,
    region: photrez_core::render::compositor::CompositeRegion,
}

#[derive(Clone, Copy)]
struct CropPreviewPivot {
    screen_x: f64,
    screen_y: f64,
    document_x: f64,
    document_y: f64,
}

#[derive(Clone, Copy)]
struct CropPreviewMapper {
    camera_x: f64,
    camera_y: f64,
    zoom: f64,
    offset: (f64, f64),
    pivot: Option<CropPreviewPivot>,
    sin: f64,
    cos: f64,
}

impl CropPreviewMapper {
    fn new(camera: Camera, crop: CropPreviewTransform) -> Option<Self> {
        let CropPreviewTransform {
            frame,
            offset,
            rotation,
        } = crop;
        let zoom = f64::from(camera.zoom);
        if !zoom.is_finite()
            || zoom <= 0.0
            || frame.is_some_and(|frame| {
                !frame.into_iter().all(f64::is_finite) || frame[2] <= 0.0 || frame[3] <= 0.0
            })
            || !offset.0.is_finite()
            || !offset.1.is_finite()
            || !rotation.is_finite()
        {
            return None;
        }
        let camera_x = f64::from(camera.x);
        let camera_y = f64::from(camera.y);
        let round_screen = |coordinate: f64| (coordinate + 0.5).floor();
        let rotation = if frame.is_some() { rotation } else { 0.0 };
        let pivot = frame.map(|[frame_x, frame_y, frame_width, frame_height]| {
            let frame_screen = (
                round_screen(frame_x * zoom + camera_x),
                round_screen(frame_y * zoom + camera_y),
                round_screen(frame_width * zoom),
                round_screen(frame_height * zoom),
            );
            let screen_x = frame_screen.0 + frame_screen.2 / 2.0;
            let screen_y = frame_screen.1 + frame_screen.3 / 2.0;
            let document_x = (screen_x - camera_x - offset.0) / zoom;
            let document_y = (screen_y - camera_y - offset.1) / zoom;
            CropPreviewPivot {
                screen_x,
                screen_y,
                document_x,
                document_y,
            }
        });
        let (sin, cos) = rotation.to_radians().sin_cos();
        Some(Self {
            camera_x,
            camera_y,
            zoom,
            offset,
            pivot,
            sin,
            cos,
        })
    }

    fn inverse(&self, x: f64, y: f64) -> (f64, f64) {
        match self.pivot {
            Some(pivot) => {
                let (dx, dy) = (x - pivot.screen_x, y - pivot.screen_y);
                (
                    pivot.document_x + (dx * self.cos + dy * self.sin) / self.zoom,
                    pivot.document_y + (-dx * self.sin + dy * self.cos) / self.zoom,
                )
            }
            None => (
                (x - self.camera_x - self.offset.0) / self.zoom,
                (y - self.camera_y - self.offset.1) / self.zoom,
            ),
        }
    }
}

fn crop_preview_source_plan_with_mapper(
    document_width: f64,
    document_height: f64,
    logical_width: f64,
    logical_height: f64,
    scale: f64,
    mapper: CropPreviewMapper,
) -> Option<CropPreviewSourcePlan> {
    if !document_width.is_finite()
        || !document_height.is_finite()
        || document_width <= 0.0
        || document_height <= 0.0
    {
        return None;
    }
    let corners = [
        mapper.inverse(0.0, 0.0),
        mapper.inverse(logical_width, 0.0),
        mapper.inverse(0.0, logical_height),
        mapper.inverse(logical_width, logical_height),
    ];
    if !corners.iter().all(|(x, y)| x.is_finite() && y.is_finite()) {
        return None;
    }
    let min_x = corners
        .iter()
        .map(|point| point.0)
        .fold(f64::INFINITY, f64::min);
    let min_y = corners
        .iter()
        .map(|point| point.1)
        .fold(f64::INFINITY, f64::min);
    let max_x = corners
        .iter()
        .map(|point| point.0)
        .fold(f64::NEG_INFINITY, f64::max);
    let max_y = corners
        .iter()
        .map(|point| point.1)
        .fold(f64::NEG_INFINITY, f64::max);
    let effective_scale = (mapper.zoom * scale).clamp(0.01, 1.0);
    let (scaled_width, scaled_height, scale_x, scale_y, pad) = if effective_scale >= 1.0 {
        (document_width, document_height, 1.0, 1.0, 1.0)
    } else {
        let scaled_width = (document_width * effective_scale).ceil().max(1.0);
        let scaled_height = (document_height * effective_scale).ceil().max(1.0);
        (
            scaled_width,
            scaled_height,
            effective_scale,
            effective_scale,
            2.0,
        )
    };
    let width_edge = scaled_document_edge(scaled_width, 1.0)?;
    let height_edge = scaled_document_edge(scaled_height, 1.0)?;
    let region_start =
        |min: f64, edge: u32| ((min - pad).floor() as i64).clamp(0, i64::from(edge)) as u32;
    let region_end =
        |max: f64, edge: u32| ((max + pad).ceil() as i64).clamp(0, i64::from(edge)) as u32;
    let x = region_start(min_x * scale_x, width_edge);
    let y = region_start(min_y * scale_y, height_edge);
    let right = region_end(max_x * scale_x, width_edge);
    let bottom = region_end(max_y * scale_y, height_edge);
    Some(CropPreviewSourcePlan {
        effective_scale,
        scaled_width,
        scaled_height,
        scale_x,
        scale_y,
        region: photrez_core::render::compositor::CompositeRegion {
            x,
            y,
            width: right.saturating_sub(x),
            height: bottom.saturating_sub(y),
        },
    })
}

#[cfg(test)]
fn crop_preview_source_plan(
    document_width: f64,
    document_height: f64,
    viewport: (f32, f32),
    window_scale: f32,
    camera: Camera,
    crop: impl Into<CropPreviewTransform>,
) -> Option<CropPreviewSourcePlan> {
    if !window_scale.is_finite() || window_scale <= 0.0 {
        return None;
    }
    let scale = f64::from(window_scale);
    let logical_width = f64::from(viewport.0);
    let logical_height = f64::from(viewport.1);
    viewport_edge((logical_width * scale) as f32)?;
    viewport_edge((logical_height * scale) as f32)?;
    let mapper = CropPreviewMapper::new(camera, crop.into())?;
    crop_preview_source_plan_with_mapper(
        document_width,
        document_height,
        logical_width,
        logical_height,
        scale,
        mapper,
    )
}

fn crop_preview_pixels(
    content: &PtzDocumentContent,
    input: &ProjectionInput,
    viewport: (f32, f32),
    window_scale: f32,
    camera: Camera,
    crop: impl Into<CropPreviewTransform>,
) -> Option<(u32, u32, Vec<u8>)> {
    if !window_scale.is_finite() || window_scale <= 0.0 {
        return None;
    }
    let scale = f64::from(window_scale);
    let logical_width = f64::from(viewport.0);
    let logical_height = f64::from(viewport.1);
    let (width, height) = (
        viewport_edge((logical_width * scale) as f32)?,
        viewport_edge((logical_height * scale) as f32)?,
    );
    let mapper = CropPreviewMapper::new(camera, crop.into())?;
    let document_width = content.width;
    let document_height = content.height;
    let plan = crop_preview_source_plan_with_mapper(
        document_width,
        document_height,
        logical_width,
        logical_height,
        scale,
        mapper,
    )?;
    let mut pixels = vec![0; rgba_byte_len(width, height)?];
    if plan.region.width == 0 || plan.region.height == 0 {
        return Some((width, height, pixels));
    }

    let source = if plan.effective_scale >= 1.0 {
        photrez_core::render::compositor::composite_layers_in_region_with_font_data(
            content,
            input,
            Some(crate::INTER),
            plan.region,
        )
        .ok()?
    } else {
        let mut scaled_content = content.clone();
        scaled_content.width = plan.scaled_width;
        scaled_content.height = plan.scaled_height;
        let layer_lods =
            scale_content_to_display(&mut scaled_content, input, plan.scale_x, plan.scale_y);
        let lod_input = LodProjectionInput {
            inner: input,
            lods: &layer_lods,
        };
        photrez_core::render::compositor::composite_layers_in_region_with_font_data(
            &scaled_content,
            &lod_input,
            Some(crate::INTER),
            plan.region,
        )
        .ok()?
    };
    for y in 0..height {
        for x in 0..width {
            let screen_x = (f64::from(x) + 0.5) / scale;
            let screen_y = (f64::from(y) + 0.5) / scale;
            let (document_x, document_y) = mapper.inverse(screen_x, screen_y);
            if document_x < 0.0
                || document_y < 0.0
                || document_x >= document_width
                || document_y >= document_height
            {
                continue;
            }
            let sample = sample_rgba_bilinear(
                &source.pixels,
                source.region.width,
                source.region.height,
                document_x * plan.scale_x - f64::from(source.region.x),
                document_y * plan.scale_y - f64::from(source.region.y),
            );
            let index = (y as usize * width as usize + x as usize) * 4;
            pixels[index..index + 4].copy_from_slice(&sample);
        }
    }
    Some((width, height, pixels))
}

fn viewport_edge(value: f32) -> Option<u32> {
    (value.is_finite()
        && value > 0.0
        && f64::from(value.ceil()) <= f64::from(crate::display::canvas_bridge::MAX_CANVAS_DIM))
    .then(|| value.ceil() as u32)
}

fn scaled_document_edge(value: f64, scale: f64) -> Option<u32> {
    let scaled = value * scale;
    (scaled.is_finite() && scaled > 0.0 && scaled.ceil() <= f64::from(u32::MAX))
        .then(|| scaled.ceil() as u32)
}

fn rgba_byte_len(width: u32, height: u32) -> Option<usize> {
    (width as usize)
        .checked_mul(height as usize)?
        .checked_mul(4)
}

fn sample_rgba_bilinear(source: &[u8], width: u32, height: u32, u: f64, v: f64) -> [u8; 4] {
    let x = (u - 0.5).clamp(0.0, f64::from(width - 1));
    let y = (v - 0.5).clamp(0.0, f64::from(height - 1));
    let x0 = x.floor() as u32;
    let y0 = y.floor() as u32;
    let x1 = (x0 + 1).min(width - 1);
    let y1 = (y0 + 1).min(height - 1);
    let fx = x - f64::from(x0);
    let fy = y - f64::from(y0);
    let mut channels = [0.0; 4];
    for (sample_x, sample_y, weight) in [
        (x0, y0, (1.0 - fx) * (1.0 - fy)),
        (x1, y0, fx * (1.0 - fy)),
        (x0, y1, (1.0 - fx) * fy),
        (x1, y1, fx * fy),
    ] {
        if weight <= 0.0 {
            continue;
        }
        let index = (sample_y as usize * width as usize + sample_x as usize) * 4;
        let alpha = f64::from(source[index + 3]);
        channels[0] += weight * f64::from(source[index]) * alpha;
        channels[1] += weight * f64::from(source[index + 1]) * alpha;
        channels[2] += weight * f64::from(source[index + 2]) * alpha;
        channels[3] += weight * alpha;
    }
    if channels[3] <= 0.0 {
        return [0; 4];
    }
    [
        (channels[0] / channels[3]).round().clamp(0.0, 255.0) as u8,
        (channels[1] / channels[3]).round().clamp(0.0, 255.0) as u8,
        (channels[2] / channels[3]).round().clamp(0.0, 255.0) as u8,
        channels[3].round().clamp(0.0, 255.0) as u8,
    ]
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct DocRect {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

impl DocRect {
    fn union(self, other: DocRect) -> DocRect {
        let left = self.x.min(other.x);
        let top = self.y.min(other.y);
        let right = (self.x + self.width).max(other.x + other.width);
        let bottom = (self.y + self.height).max(other.y + other.height);
        DocRect {
            x: left,
            y: top,
            width: right - left,
            height: bottom - top,
        }
    }
}

#[derive(Clone, Debug)]
enum EditRefresh {
    None,
    Region { layer_id: String, old: DocRect },
    Full,
}

/// Composite the visible page region at display scale: layer sources stay
/// full-resolution and only their transforms are scaled, so the compositor samples
/// at the output resolution instead of materializing a second full-document buffer.
fn projection_work(
    mut content: photrez_core::document::content::PtzDocumentContent,
    input: Arc<ProjectionInput>,
    viewport: (f32, f32),
    camera: Camera,
) -> Option<(u32, u32, u32, u32, Arc<gpui_kit::RenderImage>)> {
    let doc_w = content.width;
    let doc_h = content.height;
    if !doc_w.is_finite() || !doc_h.is_finite() || doc_w <= 0.0 || doc_h <= 0.0 {
        return None;
    }
    let (page_x, page_y, page_w, page_h) = crate::display::canvas_bridge::camera_placement(
        viewport.0,
        viewport.1,
        doc_w as f32,
        doc_h as f32,
        Some(camera),
    )?;
    if !page_w.is_finite() || page_w <= 0.0 || !page_h.is_finite() || page_h <= 0.0 {
        return None;
    }
    let left = page_x.max(0.0);
    let top = page_y.max(0.0);
    let right = (page_x + page_w).min(viewport.0);
    let bottom = (page_y + page_h).min(viewport.1);
    if right <= left || bottom <= top {
        return None;
    }
    let scale = (f64::from(page_w) / doc_w).clamp(0.01, 1.0);
    let doc_left = ((f64::from(left - page_x) / f64::from(page_w)) * doc_w)
        .floor()
        .max(0.0);
    let doc_top = ((f64::from(top - page_y) / f64::from(page_h)) * doc_h)
        .floor()
        .max(0.0);
    let doc_right = ((f64::from(right - page_x) / f64::from(page_w)) * doc_w)
        .ceil()
        .min(doc_w);
    let doc_bottom = ((f64::from(bottom - page_y) / f64::from(page_h)) * doc_h)
        .ceil()
        .min(doc_h);
    let doc_left = (doc_left - 2.0).max(0.0);
    let doc_top = (doc_top - 2.0).max(0.0);
    let doc_right = (doc_right + 2.0).min(doc_w);
    let doc_bottom = (doc_bottom + 2.0).min(doc_h);
    if doc_right <= doc_left || doc_bottom <= doc_top {
        return None;
    }

    // The compositor rejects a fractional document size, so the scaled page is
    // rounded to whole pixels and every mapping below uses the scale that
    // integer size actually implies.
    let scaled_w = (doc_w * scale).round().max(1.0);
    let scaled_h = (doc_h * scale).round().max(1.0);
    let scale_x = scaled_w / doc_w;
    let scale_y = scaled_h / doc_h;
    let region = photrez_core::render::compositor::CompositeRegion {
        x: (doc_left * scale_x).floor().clamp(0.0, scaled_w - 1.0) as u32,
        y: (doc_top * scale_y).floor().clamp(0.0, scaled_h - 1.0) as u32,
        width: ((doc_right * scale_x).ceil().clamp(0.0, scaled_w) as u32)
            .saturating_sub((doc_left * scale_x).floor().clamp(0.0, scaled_w) as u32)
            .max(1),
        height: ((doc_bottom * scale_y).ceil().clamp(0.0, scaled_h) as u32)
            .saturating_sub((doc_top * scale_y).floor().clamp(0.0, scaled_h) as u32)
            .max(1),
    };
    content.width = scaled_w;
    content.height = scaled_h;
    let layer_lods = scale_content_to_display(&mut content, &input, scale_x, scale_y);
    let lod_input = LodProjectionInput {
        inner: &input,
        lods: &layer_lods,
    };
    let output = photrez_core::render::compositor::composite_layers_in_region_with_font_data(
        &content,
        &lod_input,
        Some(crate::INTER),
        region,
    )
    .ok()?;
    let image = image_from_rgba(output.region.width, output.region.height, output.pixels).ok()?;
    let rect_x = (f64::from(output.region.x) / scale_x).floor().max(0.0) as u32;
    let rect_y = (f64::from(output.region.y) / scale_y).floor().max(0.0) as u32;
    let rect_right =
        ((f64::from(output.region.x + output.region.width) / scale_x).ceil()).min(doc_w) as u32;
    let rect_bottom =
        ((f64::from(output.region.y + output.region.height) / scale_y).ceil()).min(doc_h) as u32;
    Some((
        rect_x,
        rect_y,
        rect_right.saturating_sub(rect_x),
        rect_bottom.saturating_sub(rect_y),
        image,
    ))
}

/// The Navigator's preview box at 2x; it bounds every off-thread composite.
const NAVIGATOR_PREVIEW_W: u32 = 416;
const NAVIGATOR_PREVIEW_H: u32 = 176;

/// Composite the document into the bounded box; the projection samples mips.
fn navigator_preview_work(
    content: PtzDocumentContent,
    input: Arc<ProjectionInput>,
) -> Option<Arc<gpui_kit::RenderImage>> {
    let doc_w = content.width;
    let doc_h = content.height;
    if !doc_w.is_finite() || !doc_h.is_finite() || doc_w <= 0.0 || doc_h <= 0.0 {
        return None;
    }
    let viewport = (NAVIGATOR_PREVIEW_W as f32, NAVIGATOR_PREVIEW_H as f32);
    let zoom = (viewport.0 / doc_w as f32).min(viewport.1 / doc_h as f32);
    let camera = Camera::centred_at(viewport.0, viewport.1, doc_w as f32, doc_h as f32, zoom)?;
    projection_work(content, input, viewport, camera).map(|(_, _, _, _, image)| image)
}

impl App {
    /// Retire the Navigator preview and forget the version it showed.
    pub(crate) fn clear_navigator_preview(&mut self) {
        if let Some(preview) = self.navigator_preview.take() {
            self.retired_textures.push(preview.image);
        }
        self.navigator_preview_key = None;
        self.navigator_preview_generation = self.navigator_preview_generation.wrapping_add(1);
    }

    /// Queue a bounded preview for the active document, keyed by history version.
    pub(crate) fn maybe_schedule_navigator_preview(&mut self, cx: &mut Context<Self>) {
        let Some(active) = self.active_document.as_ref() else {
            return;
        };
        // A current CPU base paints directly; the preview stands in for a stale one.
        if !active.canvas_stale || self.navigator_preview_suspended {
            return;
        }
        let doc_id = active.doc_id.clone();
        let Some(session) = self.sessions.get(&doc_id) else {
            return;
        };
        let loaded = session.loaded_document();
        let version = loaded.document.history_version();
        let key = (doc_id, version);
        if self.navigator_preview_key.as_ref() == Some(&key) {
            return;
        }
        let content = loaded.content_snapshot().to_ptz_content();
        let mut layers = Vec::with_capacity(content.layers.len());
        for layer in content
            .layers
            .iter()
            .filter(|layer| layer.layer_type == LayerType::Raster)
        {
            let Some(canonical) = loaded.document.get_layer(&layer.id) else {
                continue;
            };
            layers.push(ProjectionLayer {
                id: layer.id.clone(),
                width: canonical.width,
                height: canonical.height,
                epoch: canonical.epoch(),
                state: canonical.current_state(),
            });
        }
        let mut masks = Vec::new();
        for layer in &content.layers {
            if let Some(mask) = loaded.document.get_mask(&layer.id) {
                masks.push((layer.id.clone(), mask.current_state()));
            }
        }
        let input = Arc::new(ProjectionInput { layers, masks });
        self.navigator_preview_key = Some(key.clone());
        self.navigator_preview_generation = self.navigator_preview_generation.wrapping_add(1);
        let generation = self.navigator_preview_generation;
        cx.spawn(async move |this, cx| {
            let image = cx
                .background_spawn(async move { navigator_preview_work(content, input) })
                .await;
            let _ = this.update(cx, |app, cx| {
                if generation != app.navigator_preview_generation {
                    return;
                }
                let Some(image) = image else {
                    return;
                };
                let replaced = app.navigator_preview.replace(NavigatorPreview {
                    doc_id: key.0,
                    image,
                });
                if let Some(replaced) = replaced {
                    app.retired_textures.push(replaced.image);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The live Crop preview inverse for the GPU path, matching `crop_preview_key`.
    pub(crate) fn gpu_crop_preview(&self, cx: &Context<Self>) -> photrez_gpu::frame::CropPreview {
        use photrez_gpu::frame::CropPreview;

        let state = self.state.read(cx);
        if state.active_tool != crate::state::ToolId::Crop
            || state.crop.interaction != crate::crop_geometry::CropInteraction::Modern
        {
            return CropPreview::default();
        }
        let creating_frame = self
            .pending_gesture
            .as_ref()
            .is_some_and(|gesture| gesture.crop_modern_create && gesture.crop_modern_drag_started);
        let frame = if creating_frame {
            None
        } else {
            state.crop.rect
        };
        let rotation = if frame.is_some() {
            state.crop.rotation
        } else {
            0.0
        };
        if state.crop.offset == (0.0, 0.0) && rotation == 0.0 {
            return CropPreview::default();
        }
        let Some(camera) = self.effective_camera() else {
            return CropPreview::default();
        };
        let zoom = f64::from(camera.zoom);
        if !zoom.is_finite() || zoom <= 0.0 {
            return CropPreview::default();
        }
        let offset = state.crop.offset;
        let (sin, cos) = rotation.to_radians().sin_cos();
        let pivot = frame.map(|[frame_x, frame_y, frame_w, frame_h]| {
            let round_screen = |coordinate: f64| (coordinate + 0.5).floor();
            let screen = (
                round_screen(frame_x * zoom + f64::from(camera.x)),
                round_screen(frame_y * zoom + f64::from(camera.y)),
                round_screen(frame_w * zoom),
                round_screen(frame_h * zoom),
            );
            let centre = (screen.0 + screen.2 / 2.0, screen.1 + screen.3 / 2.0);
            (
                (centre.0 - f64::from(camera.x) - offset.0) / zoom,
                (centre.1 - f64::from(camera.y) - offset.1) / zoom,
            )
        });
        CropPreview {
            offset_x: (offset.0 / zoom) as f32,
            offset_y: (offset.1 / zoom) as f32,
            cos: cos as f32,
            sin: sin as f32,
            pivot_x: pivot.map(|point| point.0 as f32).unwrap_or(0.0),
            pivot_y: pivot.map(|point| point.1 as f32).unwrap_or(0.0),
            has_pivot: pivot.is_some(),
        }
    }

    fn crop_preview_key(&self, cx: &Context<Self>) -> Option<CropPreviewKey> {
        let state = self.state.read(cx);
        if state.active_tool != crate::state::ToolId::Crop
            || state.crop.interaction != crate::crop_geometry::CropInteraction::Modern
        {
            return None;
        }
        let creating_frame = self
            .pending_gesture
            .as_ref()
            .is_some_and(|gesture| gesture.crop_modern_create && gesture.crop_modern_drag_started);
        let frame = if creating_frame {
            None
        } else {
            state.crop.rect
        };
        let rotation = if frame.is_some() {
            state.crop.rotation
        } else {
            0.0
        };
        if state.crop.offset == (0.0, 0.0) && rotation == 0.0 {
            return None;
        }
        let document = self.active_document.as_ref()?;
        let version = self
            .sessions
            .get(&document.doc_id)?
            .loaded_document()
            .document
            .history_version();
        let bounds = self.canvas_bounds.get()?;
        let viewport = (bounds.size.width.into(), bounds.size.height.into());
        viewport_edge(viewport.0)?;
        viewport_edge(viewport.1)?;
        let window_scale = self.window_scale;
        if !window_scale.is_finite() || window_scale <= 0.0 {
            return None;
        }
        let camera = self.effective_camera()?;
        Some(CropPreviewKey {
            doc_id: document.doc_id.clone(),
            version,
            cache_generation: self.crop_preview_cache_generation,
            viewport,
            window_scale: window_scale.to_bits(),
            camera: (
                camera.x.to_bits(),
                camera.y.to_bits(),
                camera.zoom.to_bits(),
            ),
            frame: frame.map(|frame| frame.map(f64::to_bits)),
            offset: [state.crop.offset.0.to_bits(), state.crop.offset.1.to_bits()],
            rotation: rotation.to_bits(),
        })
    }

    /// Whether a live Crop pan/rotate preview is active, CPU or GPU.
    pub(super) fn crop_transform_active(&self, cx: &Context<Self>) -> bool {
        self.crop_preview_key(cx).is_some()
    }

    /// Keep showing the newest preview while a drag tick's frame is still rendering.
    pub(super) fn crop_preview_active_for_overlay(&self, cx: &Context<Self>) -> bool {
        // The GPU path applies the live crop itself; a CPU preview would hide it.
        if self.gpu_viewport.healthy() {
            return false;
        }
        let Some(key) = self.crop_preview_key(cx) else {
            return false;
        };
        if !self
            .crop_preview_displayed_key
            .as_ref()
            .is_some_and(|shown| shown.same_projection(&key))
        {
            return false;
        }
        self.active_document
            .as_ref()
            .is_some_and(|document| document.canvas.has_crop_preview())
    }

    pub(crate) fn maybe_schedule_crop_preview(&mut self, cx: &mut Context<Self>) {
        // The GPU viewport previews the live crop in-shader, in real time.
        if self.gpu_viewport.healthy() {
            return;
        }
        let Some(key) = self.crop_preview_key(cx) else {
            self.crop_preview_displayed_key = None;
            self.crop_preview_failed = None;
            if let Some(retired) = self
                .active_document
                .as_mut()
                .and_then(|document| document.canvas.clear_crop_preview())
            {
                self.retired_textures.push(retired);
            }
            return;
        };
        if self
            .crop_preview_displayed_key
            .as_ref()
            .is_some_and(|current| current == &key)
            || self.crop_preview_running.is_some()
            || self.crop_preview_failed.as_ref() == Some(&key)
        {
            return;
        }
        let Some(cache) = self.projection_cache_for(&key.doc_id, key.version) else {
            self.crop_preview_failed = Some(key);
            return;
        };
        let content = cache.content.clone();
        let input = Arc::clone(&cache.input);
        self.crop_preview_running = Some(key.clone());
        #[cfg(test)]
        let test_gate = self.crop_preview_test_gate.take();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    #[cfg(test)]
                    if let Some(test_gate) = test_gate {
                        let _ = test_gate.await;
                    }
                    let camera = Camera {
                        x: f32::from_bits(key.camera.0),
                        y: f32::from_bits(key.camera.1),
                        zoom: f32::from_bits(key.camera.2),
                    };
                    crop_preview_pixels(
                        &content,
                        &input,
                        key.viewport,
                        f32::from_bits(key.window_scale),
                        camera,
                        CropPreviewTransform {
                            frame: key.frame.map(|frame| frame.map(f64::from_bits)),
                            offset: (f64::from_bits(key.offset[0]), f64::from_bits(key.offset[1])),
                            rotation: f64::from_bits(key.rotation),
                        },
                    )
                    .and_then(|(width, height, pixels)| image_from_rgba(width, height, pixels).ok())
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                if app.crop_preview_running.as_ref() != Some(&key) {
                    return;
                }
                app.crop_preview_running = None;
                let current = app.crop_preview_key(cx);
                // A newer frame shares the projection, but an exact current one wins.
                let exact_current = current.as_ref().is_some_and(|current| {
                    app.crop_preview_displayed_key.as_ref() == Some(current)
                });
                if !exact_current
                    && current
                        .as_ref()
                        .is_some_and(|current| current.same_projection(&key))
                {
                    if let Some(image) = result {
                        let retired = app
                            .active_document
                            .as_mut()
                            .filter(|document| document.doc_id == key.doc_id)
                            .and_then(|document| document.canvas.set_crop_preview(image));
                        if app.active_document.as_ref().is_some_and(|document| {
                            document.doc_id == key.doc_id && document.canvas.has_crop_preview()
                        }) {
                            app.crop_preview_displayed_key = Some(key.clone());
                        }
                        if let Some(retired) = retired {
                            app.retired_textures.push(retired);
                        }
                        app.crop_preview_failed = None;
                    } else {
                        app.crop_preview_failed = Some(key);
                    }
                }
                app.maybe_schedule_crop_preview(cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn apply_core_command(
        &mut self,
        doc_id: &str,
        command: Command,
        mark_dirty: bool,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if self
            .document_job
            .as_ref()
            .is_some_and(|job| job.doc_id == doc_id)
        {
            return Err("the document is busy with another operation".to_string());
        }
        // A lock change invalidates the slider preview's target set.
        if matches!(
            &command,
            Command::SetLocked { .. } | Command::SetLayersLocked { .. }
        ) {
            self.cancel_slider_preview(cx);
        }
        let added_layer = match &command {
            Command::AddLayer { id, .. } => Some(id.clone()),
            _ => None,
        };
        let deleted_layers: Vec<String> = match &command {
            Command::DeleteLayer { id } => vec![id.clone()],
            Command::DeleteLayers { ids } => ids.clone(),
            _ => Vec::new(),
        };
        let pixels_unchanged = matches!(
            command,
            Command::SelectAll
                | Command::ClearSelection
                | Command::SetSelection { .. }
                | Command::InvertSelection
                | Command::Rename { .. }
                | Command::SetLocked { .. }
                | Command::SetLayersLocked { .. }
        );
        let edit_refresh = self.command_edit_refresh(doc_id, &command);
        {
            let session = self
                .sessions
                .get_mut(doc_id)
                .ok_or_else(|| "active session is missing".to_string())?;
            session
                .loaded_document_mut()
                .document
                .apply_command((command, None))
                .map_err(|error| error.to_string())?;
        }
        // A deleted layer's scaled buffers are unreachable from every key.
        for layer_id in deleted_layers {
            self.viewport_cache.evict_layer(doc_id, &layer_id);
        }
        if unchanged_pixels_replace_pending_refresh(pixels_unchanged, self.canvas_refresh_active) {
            let _ = self.refresh_active_canvas_async(cx);
        }
        if mark_dirty {
            self.sessions
                .mark_history_dirty(doc_id)
                .map_err(|error| format!("dirty state failed: {error:?}"))?;
            self.project_layers_with_selection(added_layer.as_deref(), cx);
            match edit_refresh {
                EditRefresh::None => {
                    self.project_history(cx);
                    self.project_tabs(cx);
                    cx.notify();
                }
                EditRefresh::Region { layer_id, old } => {
                    if !self.refresh_region_after_edit(doc_id, &layer_id, old, cx) {
                        self.refresh_after_edit(cx)?;
                    }
                }
                EditRefresh::Full => self.refresh_after_edit(cx)?,
            }
            // The command added history; the cap applies after every arm.
            self.enforce_memory_policy();
        }
        Ok(())
    }

    /// Classify a command by the display work it needs; layer-local metadata edits
    /// recomposite only the union of the old and new layer bounds.
    fn command_edit_refresh(&self, doc_id: &str, command: &Command) -> EditRefresh {
        let id: &String = match command {
            Command::SetLocked { .. }
            | Command::Rename { .. }
            | Command::SetBackgroundFlag { .. }
            | Command::SetLayersLocked { .. } => return EditRefresh::None,
            Command::SetVisible { id, .. }
            | Command::SetOpacity { id, .. }
            | Command::SetBlendMode { id, .. }
            | Command::SetLayerParams { id, .. }
            | Command::SetAdjustment { id, .. }
            | Command::ApplyBasicAdjustment { id, .. }
            | Command::TransformLayer { id, .. } => id,
            Command::SetLayersVisible { ids, .. }
            | Command::SetLayersOpacity { ids, .. }
            | Command::SetLayersBlendMode { ids, .. } => {
                if ids.len() != 1 {
                    return EditRefresh::Full;
                }
                &ids[0]
            }
            Command::GroupTransformLayers { patches } => {
                if patches.len() != 1 {
                    return EditRefresh::Full;
                }
                &patches[0].id
            }
            _ => return EditRefresh::Full,
        };
        let Some(old) = self.layer_doc_rect(doc_id, id) else {
            return EditRefresh::Full;
        };
        EditRefresh::Region {
            layer_id: id.clone(),
            old,
        }
    }

    fn layer_doc_rect(&self, doc_id: &str, layer_id: &str) -> Option<DocRect> {
        let content = self
            .sessions
            .get(doc_id)?
            .loaded_document()
            .content_snapshot();
        let layer = content.layers.iter().find(|layer| layer.id == layer_id)?;
        let (width, height) = crate::app::transform_geometry::layer_frame_size(layer);
        let (x, y, width, height) =
            crate::app::transform_geometry::layer_aabb(&layer.transform, width, height);
        (x.is_finite()
            && y.is_finite()
            && width.is_finite()
            && height.is_finite()
            && width > 0.0
            && height > 0.0)
            .then_some(DocRect {
                x,
                y,
                width,
                height,
            })
    }

    /// Recomposite only the changed layer bounds and replace the intersecting display
    /// tiles; false means the region is too large or cannot be patched, so the caller
    /// falls back to the full refresh seam.
    fn refresh_region_after_edit(
        &mut self,
        doc_id: &str,
        layer_id: &str,
        old: DocRect,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(session) = self.sessions.get(doc_id) else {
            return false;
        };
        let content = session.loaded_document().content_snapshot();
        let new = self.layer_doc_rect(doc_id, layer_id);
        let union = match new {
            Some(new) => old.union(new),
            None => old,
        };
        let (doc_w, doc_h) = (content.width as u32, content.height as u32);
        let left = (union.x.floor() - 2.0).clamp(0.0, f64::from(doc_w)) as u32;
        let top = (union.y.floor() - 2.0).clamp(0.0, f64::from(doc_h)) as u32;
        let right = ((union.x + union.width).ceil() + 2.0).clamp(0.0, f64::from(doc_w)) as u32;
        let bottom = ((union.y + union.height).ceil() + 2.0).clamp(0.0, f64::from(doc_h)) as u32;
        if right <= left || bottom <= top {
            self.project_history(cx);
            self.project_tabs(cx);
            cx.notify();
            return true;
        }
        let region = photrez_core::render::compositor::CompositeRegion {
            x: left,
            y: top,
            width: right - left,
            height: bottom - top,
        };
        self.refresh_region(doc_id, region, cx)
    }

    /// Recomposite one document-space region and replace the display tiles it
    /// intersects; false means the base is stale, the region is too large for
    /// the window thread, or the patch cannot be applied, so the caller falls
    /// back to the full refresh seam.
    fn refresh_region(
        &mut self,
        doc_id: &str,
        region: photrez_core::render::compositor::CompositeRegion,
        cx: &mut Context<Self>,
    ) -> bool {
        // A healthy GPU reads canonical tiles; the caller falls back to that seam.
        if self.gpu_viewport.healthy() {
            return false;
        }
        if self
            .active_document
            .as_ref()
            .is_some_and(|active| active.canvas_stale)
        {
            return false;
        }
        let region_area = u64::from(region.width) * u64::from(region.height);
        if !region_refresh_fits(region_area) {
            return false;
        }
        let Some(session) = self.sessions.get(doc_id) else {
            return false;
        };
        let loaded = session.loaded_document();
        let content = loaded.content_snapshot();
        // A regional update is only valid while the display base still has
        // the document's size; a resize in flight keeps the full refresh.
        let document_size = (content.width as u32, content.height as u32);
        if self.active_document.as_ref().is_some_and(|active| {
            active.doc_id == doc_id && active.canvas.dimensions() != document_size
        }) {
            return false;
        }
        let Ok(composite) =
            photrez_core::render::compositor::composite_view_in_region_with_font_data(
                content,
                &loaded.document,
                Some(crate::INTER),
                region,
            )
        else {
            return false;
        };
        let Some(active) = self
            .active_document
            .as_mut()
            .filter(|active| active.doc_id == doc_id)
        else {
            return false;
        };
        let retired = active.canvas.discard_preview_patches();
        self.retired_textures.extend(retired);
        let patched = active.canvas.update_region(
            composite.region.x,
            composite.region.y,
            composite.region.width,
            composite.region.height,
            &composite.pixels,
        );
        match patched {
            Ok(retired) => {
                self.retired_textures.extend(retired);
                #[cfg(test)]
                self.region_refreshes.set(self.region_refreshes.get() + 1);
                self.project_history(cx);
                self.project_tabs(cx);
                cx.notify();
                true
            }
            Err(_) => false,
        }
    }

    /// Patch the display after an edit returned its changed tiles: the dirty
    /// region is recomposited when it fits, otherwise the full refresh runs.
    /// Multi-layer brush commits and history handoffs share this seam.
    pub(super) fn display_after_tile_edit(
        &mut self,
        doc_id: &str,
        layer_id: &str,
        patches: &[photrez_core::raster::tile::TilePatch],
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if let Some(region) = self.tile_patch_region(doc_id, layer_id, patches)
            && self.refresh_region(doc_id, region, cx)
        {
            return Ok(());
        }
        self.refresh_after_edit(cx)
    }

    /// The union of the changed tiles, mapped from the layer's buffer space
    /// into document space and clamped to the document.
    fn tile_patch_region(
        &self,
        doc_id: &str,
        layer_id: &str,
        patches: &[photrez_core::raster::tile::TilePatch],
    ) -> Option<photrez_core::render::compositor::CompositeRegion> {
        let document = self
            .sessions
            .get(doc_id)?
            .loaded_document()
            .content_snapshot();
        let layer = document.layers.iter().find(|layer| layer.id == layer_id)?;
        // The sample margin is in layer pixels: a magnified layer spreads it.
        let margin = 2.0;
        let (left, top, right, bottom) =
            tile_patch_bounds(&layer.transform, layer.width, layer.height, patches, margin)?;
        let left = (left.floor() - margin).clamp(0.0, document.width) as u32;
        let top = (top.floor() - margin).clamp(0.0, document.height) as u32;
        let right = (right.ceil() + margin).clamp(0.0, document.width) as u32;
        let bottom = (bottom.ceil() + margin).clamp(0.0, document.height) as u32;
        (right > left && bottom > top).then_some(
            photrez_core::render::compositor::CompositeRegion {
                x: left,
                y: top,
                width: right - left,
                height: bottom - top,
            },
        )
    }

    /// Full refresh for a normal edit: large documents keep the base tiles stale and
    /// paint a viewport-resolution projection instead, and the exact base is rebuilt
    /// only when a reader asks for it.
    pub(crate) fn refresh_after_edit(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        #[cfg(test)]
        self.refresh_after_edits
            .set(self.refresh_after_edits.get() + 1);
        // A healthy GPU viewport consumes the document directly: keep the CPU
        // canvas marked stale (rebuilt only on fallback) and skip the CPU
        // projection composite entirely. A resize still rebuilds, because the
        // canvas geometry is what the GPU viewport places.
        let core_dims = self.active_document.as_ref().and_then(|document| {
            self.sessions.get(&document.doc_id).map(|session| {
                let content = session.loaded_document().content_snapshot();
                (content.width as u32, content.height as u32)
            })
        });
        let dims_match = self.active_document.as_ref().is_none_or(|document| {
            core_dims.is_none_or(|dims| document.canvas.dimensions() == dims)
        });
        if self.gpu_viewport.healthy() {
            if !dims_match && let Some((width, height)) = core_dims {
                if let Some(active) = self.active_document.as_mut() {
                    let retired = std::mem::replace(
                        &mut active.canvas,
                        CanvasImage::placeholder(width, height),
                    );
                    self.retired_textures.extend(retired.into_textures());
                    active.canvas_stale = true;
                }
                self.clear_navigator_preview();
                self.projection_key = None;
                self.project_history(cx);
                self.project_tabs(cx);
                cx.notify();
                self.enforce_memory_policy();
                return Ok(());
            }
            if dims_match {
                if let Some(active) = self.active_document.as_mut() {
                    active.canvas_stale = true;
                    if let Some(retired) = active.canvas.clear_projection() {
                        self.retired_textures.push(retired);
                    }
                }
                self.projection_key = None;
                self.project_history(cx);
                self.project_tabs(cx);
                cx.notify();
                self.enforce_memory_policy();
                return Ok(());
            }
        }
        let (large, dims_match) = self
            .active_document
            .as_ref()
            .map(|document| {
                let (width, height) = document.canvas.dimensions();
                let core_dims = self
                    .sessions
                    .get(&document.doc_id)
                    .map(|session| session.loaded_document().content_snapshot())
                    .map(|content| (content.width as u32, content.height as u32));
                let display_pixels = u64::from(width) * u64::from(height);
                // A resize chooses its rebuild path by the target it is moving
                // to, so a small-to-large resize never rebuilds in the foreground.
                let target_pixels = core_dims.map(|(w, h)| u64::from(w) * u64::from(h));
                (
                    display_pixels >= LARGE_CANVAS_PIXELS
                        || target_pixels.is_some_and(|pixels| pixels >= LARGE_CANVAS_PIXELS),
                    core_dims == Some((width, height)),
                )
            })
            .unwrap_or((false, true));
        let result = if large && dims_match {
            if let Some(active) = self.active_document.as_mut() {
                active.canvas_stale = true;
                if let Some(retired) = active.canvas.clear_projection() {
                    self.retired_textures.push(retired);
                }
            }
            self.projection_key = None;
            self.project_history(cx);
            self.project_tabs(cx);
            cx.notify();
            self.maybe_schedule_viewport_projection(cx);
            Ok(())
        } else if large {
            self.refresh_active_canvas_async(cx)
        } else {
            self.refresh_active_canvas(cx)
        };
        self.enforce_memory_policy();
        result
    }

    /// Build or reuse the full-resolution source cache for a projection; buffers are
    /// keyed by layer epoch, so an edit that leaves a layer's pixels untouched reuses
    /// the shared buffer instead of copying it.
    pub(super) fn projection_cache_for(
        &mut self,
        doc_id: &str,
        version: u64,
    ) -> Option<Arc<ProjectionCache>> {
        if let Some(cache) = &self.projection_cache
            && cache.doc_id == doc_id
            && cache.version == version
        {
            return Some(Arc::clone(cache));
        }
        let session = self.sessions.get(doc_id)?;
        let loaded = session.loaded_document();
        let content = loaded.content_snapshot();
        let previous = self
            .projection_cache
            .as_ref()
            .filter(|cache| cache.doc_id == doc_id);
        let mut layers = Vec::new();
        for layer in content
            .layers
            .iter()
            .filter(|layer| layer.layer_type == LayerType::Raster)
        {
            let canonical = loaded.document.get_layer(&layer.id)?;
            let epoch = loaded.document.get_epoch(&layer.id).ok()?;
            let reused = previous
                .and_then(|cache| {
                    cache
                        .input
                        .layers
                        .iter()
                        .find(|cached| cached.id == layer.id)
                })
                .filter(|cached| {
                    cached.epoch == epoch
                        && cached.width == canonical.width
                        && cached.height == canonical.height
                });
            let state = match reused {
                Some(cached) => Arc::clone(&cached.state),
                None => {
                    #[cfg(test)]
                    self.projection_source_rebuilds
                        .set(self.projection_source_rebuilds.get() + 1);
                    canonical.current_state()
                }
            };
            layers.push(ProjectionLayer {
                id: layer.id.clone(),
                width: canonical.width,
                height: canonical.height,
                epoch,
                state,
            });
        }
        let mut masks = Vec::new();
        for layer in content.layers {
            if let Some(mask) = loaded.document.get_mask(&layer.id) {
                masks.push((layer.id.clone(), mask.current_state()));
            }
        }
        let cache = Arc::new(ProjectionCache {
            doc_id: doc_id.to_string(),
            version,
            content: content.to_ptz_content(),
            input: Arc::new(ProjectionInput { layers, masks }),
        });
        self.projection_cache = Some(Arc::clone(&cache));
        Some(cache)
    }

    pub(super) fn invalidate_projection_for_document_replacement(&mut self, doc_id: &str) {
        self.projection_generation = self.projection_generation.wrapping_add(1);
        self.crop_preview_cache_generation = self.crop_preview_cache_generation.wrapping_add(1);
        self.crop_preview_displayed_key = None;
        self.crop_preview_failed = None;
        self.projection_key = None;
        if self
            .projection_cache
            .as_ref()
            .is_some_and(|cache| cache.doc_id == doc_id)
        {
            self.projection_cache = None;
        }
    }

    /// Queue one viewport-resolution composite for the current camera and document
    /// version; the full-resolution base stays untouched.
    pub(crate) fn maybe_schedule_viewport_projection(&mut self, cx: &mut Context<Self>) {
        if self.gpu_viewport.healthy() {
            return;
        }
        let Some(active) = self.active_document.as_ref() else {
            return;
        };
        if !active.canvas_stale {
            return;
        }
        let Some(bounds) = self.canvas_bounds.get() else {
            return;
        };
        let Some(camera) = self.effective_camera() else {
            return;
        };
        let doc_id = active.doc_id.clone();
        let Some(version) = self
            .sessions
            .get(&doc_id)
            .map(|session| session.loaded_document().document.history_version())
        else {
            return;
        };
        let width: f32 = bounds.size.width.into();
        let height: f32 = bounds.size.height.into();
        let key = ProjectionKey {
            doc_id: doc_id.clone(),
            version,
            bounds: (width.ceil() as u32, height.ceil() as u32),
            camera: (
                camera.x.to_bits(),
                camera.y.to_bits(),
                camera.zoom.to_bits(),
            ),
        };
        if self.projection_key.as_ref() == Some(&key) {
            return;
        }
        self.projection_key = Some(key.clone());
        self.projection_generation = self.projection_generation.wrapping_add(1);
        let generation = self.projection_generation;
        let Some(cache) = self.projection_cache_for(&doc_id, version) else {
            return;
        };
        let input = Arc::clone(&cache.input);
        let content = cache.content.clone();
        let viewport = (width, height);
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move { projection_work(content, input, viewport, camera) })
                .await;
            let _ = this.update(cx, |app, cx| {
                if generation != app.projection_generation
                    || app.projection_key.as_ref() != Some(&key)
                {
                    return;
                }
                let Some(active) = app
                    .active_document
                    .as_mut()
                    .filter(|active| active.doc_id == doc_id)
                else {
                    return;
                };
                if let Some((x, y, width, height, image)) = result {
                    if let Some(retired) = active.canvas.set_projection(x, y, width, height, image)
                    {
                        app.retired_textures.push(retired);
                    }
                    cx.notify();
                } else {
                    let _ = app.refresh_active_canvas_async(cx);
                }
            });
        })
        .detach();
    }

    /// Bring the exact base tiles up to date; projection-only edits leave the base
    /// stale, so tools that read its pixels call this first.
    pub(crate) fn ensure_canvas_current(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        // The GPU viewport reads the canonical tiles directly, so no CPU base
        // is built while it is healthy; a later refusal rebuilds lazily.
        if self.gpu_viewport.healthy() {
            return Ok(());
        }
        if self
            .active_document
            .as_ref()
            .is_some_and(|active| active.canvas_stale)
        {
            self.refresh_active_canvas(cx)?;
        }
        Ok(())
    }

    /// Recompose the active document after a core mutation.
    pub(crate) fn refresh_active_canvas(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        self.canvas_refresh_generation = self.canvas_refresh_generation.wrapping_add(1);
        self.canvas_refresh_active = false;
        self.projection_generation = self.projection_generation.wrapping_add(1);
        self.projection_key = None;
        #[cfg(test)]
        self.full_composites.set(self.full_composites.get() + 1);
        let (_, loaded) = self.active_loaded()?;
        let composite = {
            let content = loaded.content_snapshot();
            photrez_core::render::compositor::composite_view_with_font_data(
                content,
                &loaded.document,
                Some(crate::INTER),
            )
            .map_err(|error| error.to_string())?
        };
        let canvas = CanvasImage::from_rgba(composite.width, composite.height, composite.pixels)
            .map_err(|error| format!("{error:?}"))?;
        if let Some(active) = self.active_document.as_mut() {
            let retired = std::mem::replace(&mut active.canvas, canvas);
            self.retired_textures.extend(retired.into_textures());
            active.canvas_stale = false;
        }
        self.clear_navigator_preview();
        self.project_history(cx);
        self.project_tabs(cx);
        cx.notify();
        Ok(())
    }

    /// Composite the active document on a background executor, then swap the canvas on
    /// the foreground; stale completions are ignored when the document or history
    /// version moves.
    pub(crate) fn refresh_active_canvas_async(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let (doc_id, loaded) = self.active_loaded()?;
        let (content, input, version) = {
            let content = loaded.content_snapshot().to_ptz_content();
            let version = loaded.document.history_version();
            let mut layers = Vec::with_capacity(content.layers.len());
            for layer in content
                .layers
                .iter()
                .filter(|layer| layer.layer_type == LayerType::Raster)
            {
                let canonical = loaded
                    .document
                    .get_layer(&layer.id)
                    .ok_or_else(|| "loaded layer pixels are missing".to_string())?;
                layers.push(ProjectionLayer {
                    id: layer.id.clone(),
                    width: canonical.width,
                    height: canonical.height,
                    epoch: canonical.epoch(),
                    state: canonical.current_state(),
                });
            }
            let mut masks = Vec::new();
            for layer in &content.layers {
                if let Some(mask) = loaded.document.get_mask(&layer.id) {
                    masks.push((layer.id.clone(), mask.current_state()));
                }
            }
            (content, ProjectionInput { layers, masks }, version)
        };
        self.canvas_refresh_generation = self.canvas_refresh_generation.wrapping_add(1);
        self.canvas_refresh_active = true;
        // The base still holds the pre-resize pixels, so a reader that runs before this
        // composite lands must rebuild the base, not read the stale one.
        if let Some(active) = self.active_document.as_mut()
            && active.doc_id == doc_id
        {
            active.canvas_stale = true;
        }
        let generation = self.canvas_refresh_generation;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    let composite =
                        photrez_core::render::compositor::composite_layers_with_font_data(
                            &content,
                            &input,
                            Some(crate::INTER),
                        )
                        .map_err(|error| error.to_string())?;
                    CanvasImage::from_rgba(composite.width, composite.height, composite.pixels)
                        .map_err(|error| format!("{error:?}"))
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                app.finish_canvas_refresh_async(&doc_id, version, generation, result, cx);
            });
        })
        .detach();
        Ok(())
    }

    pub(crate) fn finish_canvas_refresh_async(
        &mut self,
        doc_id: &str,
        version: u64,
        generation: u64,
        result: Result<CanvasImage, String>,
        cx: &mut Context<Self>,
    ) {
        // A stale completion must not clear the flag for the refresh that replaced it;
        // only the current generation owns it.
        if generation != self.canvas_refresh_generation {
            return;
        }
        self.canvas_refresh_active = false;
        let active = match self.active_document.as_mut() {
            Some(active) if active.doc_id == doc_id => active,
            _ => return,
        };
        if self
            .sessions
            .get(doc_id)
            .map(|session| session.loaded_document().document.history_version())
            != Some(version)
        {
            return;
        }
        let canvas = match result {
            Ok(canvas) => canvas,
            Err(error) => {
                self.set_status_error(Some(format!("Canvas refresh: {error}")), cx);
                return;
            }
        };
        self.projection_generation = self.projection_generation.wrapping_add(1);
        self.projection_key = None;
        #[cfg(test)]
        self.full_composites.set(self.full_composites.get() + 1);
        let retired = std::mem::replace(&mut active.canvas, canvas);
        self.retired_textures.extend(retired.into_textures());
        active.canvas_stale = false;
        self.clear_navigator_preview();
        self.project_history(cx);
        self.project_tabs(cx);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use photrez_core::raster::state_node::{StateNode, TileGrid};

    fn crop_preview_fixture() -> (PtzDocumentContent, ProjectionInput) {
        use photrez_core::document::content::{BlendMode, LayerType, PtzLayer, Transform2D};

        let pixels: Vec<u8> = (1..=9).flat_map(|red| [red, 0, 0, 255]).collect();
        let layer = PtzLayer {
            id: "preview".to_owned(),
            name: "Preview".to_owned(),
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
                x: 0.0,
                y: 0.0,
                scale_x: 1.0,
                scale_y: 1.0,
                rotation: 0.0,
                flip_h: false,
                flip_v: false,
            },
            width: 3.0,
            height: 3.0,
            shape_params: None,
            text_data: None,
            mask: None,
            clipping_mask: None,
        };
        let content = PtzDocumentContent {
            id: "crop-preview".to_owned(),
            name: "Crop preview".to_owned(),
            width: 3.0,
            height: 3.0,
            layers: vec![layer],
            selection: None,
        };
        let input = ProjectionInput {
            layers: vec![ProjectionLayer {
                id: "preview".to_owned(),
                width: 3,
                height: 3,
                epoch: 1,
                state: Arc::new(StateNode::new(TileGrid::from_row_major(3, 3, &pixels), 1)),
            }],
            masks: Vec::new(),
        };
        (content, input)
    }

    fn state_of(width: u32, height: u32, bytes: &[u8]) -> Arc<StateNode> {
        Arc::new(StateNode::new(
            TileGrid::from_row_major(width, height, bytes),
            1,
        ))
    }

    fn grid_bytes(layer: &ProjectionLayer) -> Vec<u8> {
        layer.state.grid.to_row_major()
    }

    fn set_pixels(input: &mut ProjectionInput, index: usize, bytes: &[u8]) {
        input.layers[index].state = state_of(3, 3, bytes);
    }

    /// The window-thread region budget is the parallel compositor's 4.5 MP.
    #[test]
    fn region_refresh_budget_rejects_large_window_thread_composites() {
        assert!(region_refresh_fits(4_500_000));
        assert!(!region_refresh_fits(4_500_001));
        assert!(!region_refresh_fits(6_000_000), "half a 12 MP page");
        assert!(
            region_refresh_fits(120_000),
            "a small document stays inline"
        );
    }

    #[test]
    fn a_selection_bump_replaces_an_in_flight_refresh() {
        assert!(unchanged_pixels_replace_pending_refresh(true, true));
        assert!(!unchanged_pixels_replace_pending_refresh(false, true));
        assert!(!unchanged_pixels_replace_pending_refresh(true, false));
    }

    #[test]
    fn crop_preview_transforms_the_composited_pixels_in_viewport_space() {
        let (content, input) = crop_preview_fixture();
        let camera = Camera::new(0.0, 0.0, 1.0).expect("valid camera");
        let rotated = crop_preview_pixels(
            &content,
            &input,
            (3.0, 3.0),
            1.0,
            camera,
            crate::crop_geometry::CropSnapshot {
                frame: [0.0, 0.0, 3.0, 3.0],
                offset: (0.0, 0.0),
                rotation: 90.0,
            },
        )
        .expect("rotation preview");
        assert_eq!(
            &rotated.2[..4],
            &[7, 0, 0, 255],
            "positive rotation moves the bottom-left source pixel to the top-left"
        );

        let moved = crop_preview_pixels(
            &content,
            &input,
            (3.0, 3.0),
            1.0,
            camera,
            crate::crop_geometry::CropSnapshot {
                frame: [0.0, 0.0, 3.0, 3.0],
                offset: (1.0, 0.0),
                rotation: 0.0,
            },
        )
        .expect("offset preview");
        assert_eq!(&moved.2[..4], &[0, 0, 0, 0]);
        assert_eq!(&moved.2[4..8], &[1, 0, 0, 255]);
        assert_eq!(&moved.2[8..12], &[2, 0, 0, 255]);

        let moved_past_right_edge = crop_preview_pixels(
            &content,
            &input,
            (3.0, 3.0),
            1.0,
            camera,
            crate::crop_geometry::CropSnapshot {
                frame: [0.0, 0.0, 3.0, 3.0],
                offset: (-1.0, 0.0),
                rotation: 0.0,
            },
        )
        .expect("right-edge clipping preview");
        assert_eq!(&moved_past_right_edge.2[..4], &[2, 0, 0, 255]);
        assert_eq!(&moved_past_right_edge.2[4..8], &[3, 0, 0, 255]);
        assert_eq!(&moved_past_right_edge.2[8..12], &[0, 0, 0, 0]);
    }

    #[test]
    fn crop_preview_without_a_frame_keeps_the_offset_and_ignores_rotation() {
        let (content, input) = crop_preview_fixture();
        let camera = Camera::new(0.0, 0.0, 1.0).expect("valid camera");
        let preview = |rotation| {
            crop_preview_pixels(
                &content,
                &input,
                (3.0, 3.0),
                1.0,
                camera,
                CropPreviewTransform {
                    frame: None,
                    offset: (1.0, 0.0),
                    rotation,
                },
            )
            .expect("no-frame preview")
        };
        let rotated = preview(37.0);
        assert_eq!(rotated, preview(0.0));
        assert_eq!(&rotated.2[..4], &[0, 0, 0, 0]);
        assert_eq!(&rotated.2[4..8], &[1, 0, 0, 255]);
        assert_eq!(&rotated.2[8..12], &[2, 0, 0, 255]);
    }

    #[test]
    fn crop_preview_composites_transformed_layers_before_viewport_sampling() {
        let (mut content, input) = crop_preview_fixture();
        content.layers[0].transform = photrez_core::document::content::Transform2D {
            x: 0.25,
            y: -0.5,
            scale_x: 1.25,
            scale_y: 0.75,
            rotation: 27.0,
            flip_h: true,
            flip_v: false,
        };
        let composited =
            photrez_core::render::compositor::composite_layers_in_region_with_font_data(
                &content,
                &input,
                Some(crate::INTER),
                photrez_core::render::compositor::CompositeRegion {
                    x: 0,
                    y: 0,
                    width: 3,
                    height: 3,
                },
            )
            .expect("transformed composite");
        let preview = crop_preview_pixels(
            &content,
            &input,
            (3.0, 3.0),
            1.0,
            Camera::new(0.0, 0.0, 1.0).expect("valid camera"),
            crate::crop_geometry::CropSnapshot {
                frame: [0.0, 0.0, 3.0, 3.0],
                offset: (0.0, 0.0),
                rotation: 0.0,
            },
        )
        .expect("transformed-layer preview");
        assert_eq!(preview.2, composited.pixels);
        assert_ne!(
            preview.2.as_slice(),
            grid_bytes(&input.layers[0]).as_slice()
        );
    }

    #[test]
    fn rotated_crop_preview_matches_the_executed_apply_output() {
        use photrez_core::document::content::{PtzDocumentContent, PtzLayer, Transform2D};
        use photrez_core::pixel::Document;

        let (mut content, input) = crop_preview_fixture();
        let frame = [0.0, 0.0, 3.0, 3.0];
        let offset = (1.0, 0.0);
        let rotation = 90.0;
        let camera = Camera::new(0.0, 0.0, 1.0).expect("valid camera");
        let preview = crop_preview_pixels(
            &content,
            &input,
            (3.0, 3.0),
            1.0,
            camera,
            crate::crop_geometry::CropSnapshot {
                frame,
                offset,
                rotation,
            },
        )
        .expect("rotated crop preview");
        let region = crate::crop_geometry::crop_apply_region(
            crate::crop_geometry::CropInteraction::Modern,
            frame,
            offset,
            crate::crop_geometry::CropViewport {
                pan_x: 0.0,
                pan_y: 0.0,
                zoom: 1.0,
            },
        );

        let mut core = Document::new();
        core.add_empty_layer("preview", 3, 3);
        core.seed(PtzDocumentContent {
            id: "preview-doc".to_owned(),
            name: "Preview".to_owned(),
            width: 3.0,
            height: 3.0,
            layers: vec![PtzLayer {
                id: "preview".to_owned(),
                name: "Preview".to_owned(),
                layer_type: photrez_core::document::content::LayerType::Raster,
                visible: true,
                opacity: 1.0,
                locked: false,
                is_background: None,
                lock_transparency: None,
                lock_position: None,
                lock_rotation: None,
                has_adjustments: None,
                basic_adjustment: None,
                resource_id: Some(1),
                blend_mode: photrez_core::document::content::BlendMode::Normal,
                transform: Transform2D {
                    x: 0.0,
                    y: 0.0,
                    scale_x: 1.0,
                    scale_y: 1.0,
                    rotation: 0.0,
                    flip_h: false,
                    flip_v: false,
                },
                width: 3.0,
                height: 3.0,
                shape_params: None,
                text_data: None,
                mask: None,
                clipping_mask: None,
            }],
            selection: None,
        })
        .expect("seed preview document");
        core.apply_command((
            Command::ApplyCrop {
                x: region[0].round(),
                y: region[1].round(),
                width: region[2].round(),
                height: region[3].round(),
                rotation: Some(crate::crop_geometry::modern_apply_rotation(rotation)),
                target_width: None,
                target_height: None,
                delete_cropped_pixels: false,
                fill_background: None,
            },
            None,
        ))
        .expect("core ApplyCrop command");
        let applied = core.view();
        assert_eq!((applied.width, applied.height), (3.0, 3.0));
        let layer = applied
            .layers
            .iter()
            .find(|layer| layer.id == "preview")
            .expect("applied raster layer");
        content.width = 3.0;
        content.height = 3.0;
        content.layers[0].transform = Transform2D {
            x: layer.transform.x,
            y: layer.transform.y,
            scale_x: layer.transform.scale_x,
            scale_y: layer.transform.scale_y,
            rotation: layer.transform.rotation,
            flip_h: layer.transform.flip_h,
            flip_v: layer.transform.flip_v,
        };
        let output = photrez_core::render::compositor::composite_layers_in_region_with_font_data(
            &content,
            &input,
            Some(crate::INTER),
            photrez_core::render::compositor::CompositeRegion {
                x: 0,
                y: 0,
                width: 3,
                height: 3,
            },
        )
        .expect("composite after ApplyCrop");
        assert_eq!(
            (preview.0, preview.1),
            (output.region.width, output.region.height)
        );
        assert_eq!(preview.2, output.pixels);
        assert_eq!(&preview.2[12..16], &[7, 0, 0, 255]);
    }

    #[test]
    fn crop_preview_landmarks_match_the_modern_apply_region() {
        let (content, input) = crop_preview_fixture();
        let frame = [0.0, 0.0, 2.0, 2.0];
        let offset = (-1.0, 0.0);
        let apply_region = crate::crop_geometry::crop_apply_region(
            crate::crop_geometry::CropInteraction::Modern,
            frame,
            offset,
            crate::crop_geometry::CropViewport {
                pan_x: 0.0,
                pan_y: 0.0,
                zoom: 1.0,
            },
        );
        assert_eq!(apply_region, [1.0, 0.0, 2.0, 2.0]);

        let camera = Camera::new(0.0, 0.0, 1.0).expect("valid camera");
        let preview = crop_preview_pixels(
            &content,
            &input,
            (3.0, 3.0),
            1.0,
            camera,
            crate::crop_geometry::CropSnapshot {
                frame,
                offset,
                rotation: 0.0,
            },
        )
        .expect("offset preview");
        for y in 0..2_u32 {
            for x in 0..2_u32 {
                let preview_index = (y as usize * preview.0 as usize + x as usize) * 4;
                let source_index =
                    (((apply_region[1] as u32 + y) * 3 + apply_region[0] as u32 + x) * 4) as usize;
                assert_eq!(
                    &preview.2[preview_index..preview_index + 4],
                    &grid_bytes(&input.layers[0])[source_index..source_index + 4],
                    "preview landmark ({x}, {y}) must come from the applied crop region"
                );
            }
        }
    }

    #[test]
    fn crop_preview_raster_size_tracks_the_window_scale() {
        let (content, input) = crop_preview_fixture();
        let camera = Camera::new(0.0, 0.0, 1.0).expect("valid camera");
        let preview = crop_preview_pixels(
            &content,
            &input,
            (3.0, 3.0),
            2.0,
            camera,
            crate::crop_geometry::CropSnapshot {
                frame: [0.0, 0.0, 3.0, 3.0],
                offset: (0.0, 0.0),
                rotation: 0.0,
            },
        )
        .expect("high-DPI preview");
        assert_eq!((preview.0, preview.1), (6, 6));
        let red = (0..preview.0 as usize)
            .map(|x| preview.2[x * 4])
            .collect::<Vec<_>>();
        assert_eq!(red, [1, 1, 2, 2, 3, 3]);
    }

    #[test]
    fn crop_preview_samples_the_unscaled_composite_at_fractional_zoom_and_pan() {
        let (content, mut input) = crop_preview_fixture();
        set_pixels(
            &mut input,
            0,
            &(0..9)
                .flat_map(|index| [u8::from(index % 3 == 1) * 255, 0, 0, 255])
                .collect::<Vec<_>>(),
        );
        let camera = Camera::new(2.25, 0.75, 1.5).expect("valid camera");
        let preview = crop_preview_pixels(
            &content,
            &input,
            (8.0, 6.0),
            1.0,
            camera,
            crate::crop_geometry::CropSnapshot {
                frame: [0.0, 0.0, 2.0, 2.0],
                offset: (0.25, 0.75),
                rotation: 90.0,
            },
        )
        .expect("fractional transform preview");
        let pixel = (2 * preview.0 as usize + 3) * 4;
        assert_eq!(
            &preview.2[pixel..pixel + 4],
            &[43, 0, 0, 255],
            "the source composite is filtered once at the transformed screen sample"
        );
        assert_eq!((content.width, content.height), (3.0, 3.0));
        assert_eq!(content.layers[0].transform.scale_x, 1.0);
    }

    #[test]
    fn crop_preview_rounds_negative_half_screen_edges_like_the_oracle() {
        let (content, mut input) = crop_preview_fixture();
        set_pixels(
            &mut input,
            0,
            &(0..9)
                .flat_map(|index| [u8::from(index % 3 == 1) * 255, 0, 0, 255])
                .collect::<Vec<_>>(),
        );
        let camera = Camera::new(0.0, 0.0, 1.0).expect("valid camera");
        let preview = crop_preview_pixels(
            &content,
            &input,
            (3.0, 3.0),
            1.0,
            camera,
            crate::crop_geometry::CropSnapshot {
                frame: [-0.5, 0.0, 2.5, 2.0],
                offset: (0.0, 0.0),
                rotation: 90.0,
            },
        )
        .expect("negative half-pixel frame preview");
        let pixel = (preview.0 as usize + 1) * 4;
        assert_eq!(
            &preview.2[pixel..pixel + 4],
            &[128, 0, 0, 255],
            "Math.round maps -0.5 to zero before finding the image pivot"
        );
    }

    #[test]
    fn crop_preview_composites_transparent_layers_without_mutating_content() {
        let (mut content, mut input) = crop_preview_fixture();
        let transparent_red_and_opaque_red = (0..9)
            .flat_map(|index| match index {
                4 => [80, 10, 20, 255],
                _ => [255, 0, 0, 0],
            })
            .collect::<Vec<_>>();
        set_pixels(&mut input, 0, &transparent_red_and_opaque_red);

        let mut upper = content.layers[0].clone();
        upper.id = "preview-upper".to_owned();
        upper.name = "Preview upper".to_owned();
        let mut upper_pixels = vec![0; 3 * 3 * 4];
        upper_pixels[4 * 4..5 * 4].copy_from_slice(&[10, 20, 240, 128]);
        content.layers.insert(0, upper);
        input.layers.push(ProjectionLayer {
            id: "preview-upper".to_owned(),
            width: 3,
            height: 3,
            epoch: 2,
            state: state_of(3, 3, &upper_pixels),
        });

        let content_before = content.clone();
        let input_before = input
            .layers
            .iter()
            .map(|layer| Arc::clone(&layer.state))
            .collect::<Vec<_>>();
        let camera = Camera::new(0.0, 0.0, 1.0).expect("valid camera");
        let preview = crop_preview_pixels(
            &content,
            &input,
            (3.0, 3.0),
            1.0,
            camera,
            crate::crop_geometry::CropSnapshot {
                frame: [0.0, 0.0, 3.0, 3.0],
                offset: (0.0, 0.0),
                rotation: 0.0,
            },
        )
        .expect("layered preview");

        let transparent_pixel = 0;
        let composited_pixel = (preview.0 as usize + 1) * 4;
        assert_eq!(
            &preview.2[transparent_pixel..transparent_pixel + 4],
            &[0, 0, 0, 0]
        );
        assert_eq!(
            &preview.2[composited_pixel..composited_pixel + 4],
            &[45, 15, 130, 255]
        );
        assert_eq!(content, content_before);
        assert!(
            input
                .layers
                .iter()
                .zip(input_before)
                .all(|(layer, before)| Arc::ptr_eq(&layer.state, &before))
        );
    }

    #[test]
    fn crop_preview_uses_the_oracle_rounded_frame_for_its_rotation_pivot() {
        let (content, mut input) = crop_preview_fixture();
        set_pixels(
            &mut input,
            0,
            &(0..9)
                .flat_map(|index| [u8::from(index % 3 == 1) * 255, 0, 0, 255])
                .collect::<Vec<_>>(),
        );
        let camera = Camera::new(2.25, 0.75, 1.5).expect("valid camera");
        let preview = crop_preview_pixels(
            &content,
            &input,
            (8.0, 6.0),
            1.0,
            camera,
            crate::crop_geometry::CropSnapshot {
                frame: [0.2, 0.2, 1.2, 1.2],
                offset: (0.0, 0.0),
                rotation: 90.0,
            },
        )
        .expect("fractional frame preview");
        let pixel = (2 * preview.0 as usize + 4) * 4;
        assert_eq!(
            &preview.2[pixel..pixel + 4],
            &[255, 0, 0, 255],
            "the image pivot follows the frame rounded into screen pixels"
        );
    }

    /// Tile bounds arrive in the edited layer's buffer space; an offset or
    /// rotated layer must map them into document space before the region
    /// patch, or the wrong document pixels get replaced.
    #[test]
    fn tile_bounds_map_from_layer_space_to_document_space() {
        let identity = Transform2D {
            x: 0.0,
            y: 0.0,
            scale_x: 1.0,
            scale_y: 1.0,
            rotation: 0.0,
            flip_h: false,
            flip_v: false,
        };
        assert_eq!(
            layer_rect_aabb(&identity, 100.0, 80.0, (10.0, 20.0, 30.0, 40.0)),
            Some((10.0, 20.0, 30.0, 40.0))
        );
        let offset = Transform2D {
            x: 5.0,
            y: 7.0,
            ..identity.clone()
        };
        assert_eq!(
            layer_rect_aabb(&offset, 100.0, 80.0, (10.0, 20.0, 30.0, 40.0)),
            Some((15.0, 27.0, 30.0, 40.0))
        );
        let rotated = Transform2D {
            rotation: 90.0,
            ..identity
        };
        let mapped = layer_rect_aabb(&rotated, 100.0, 80.0, (10.0, 20.0, 30.0, 40.0))
            .expect("rotated bounds");
        assert!(
            (mapped.2 - 40.0).abs() < 1e-9 && (mapped.3 - 30.0).abs() < 1e-9,
            "rotation swaps the extents: {mapped:?}"
        );
    }

    /// A tile patch is `(x, y, w, h)`. Reading `right`/`bottom` as the width
    /// and height inflates a multi-tile union past the refresh limit, and
    /// storing a width in the far-edge slot makes a single offset tile union
    /// smaller than its own origin.
    #[test]
    fn tile_patch_union_keeps_widths_out_of_the_far_edge_slots() {
        let identity = Transform2D {
            x: 0.0,
            y: 0.0,
            scale_x: 1.0,
            scale_y: 1.0,
            rotation: 0.0,
            flip_h: false,
            flip_v: false,
        };
        let tile = |x: i64, y: i64| photrez_core::raster::tile::TilePatch {
            x,
            y,
            w: 256,
            h: 256,
            data: Vec::new(),
        };
        assert_eq!(
            tile_patch_bounds(&identity, 4096.0, 1024.0, &[tile(256, 0)], 0.0),
            Some((256.0, 0.0, 512.0, 256.0)),
            "a single offset tile spans its own width"
        );
        assert_eq!(
            tile_patch_bounds(&identity, 4096.0, 1024.0, &[tile(0, 0), tile(256, 0)], 0.0),
            Some((0.0, 0.0, 512.0, 256.0)),
            "two adjacent tiles span 512 px, not 768"
        );
        let offset = Transform2D {
            x: 100.0,
            y: 40.0,
            ..identity
        };
        assert_eq!(
            tile_patch_bounds(&offset, 4096.0, 1024.0, &[tile(0, 0), tile(256, 0)], 0.0),
            Some((100.0, 40.0, 612.0, 296.0))
        );
        let magnified = Transform2D {
            scale_x: 8.0,
            scale_y: 8.0,
            ..identity
        };
        let plain = tile_patch_bounds(&magnified, 4096.0, 1024.0, &[tile(512, 0)], 0.0)
            .expect("plain bounds");
        let widened = tile_patch_bounds(&magnified, 4096.0, 1024.0, &[tile(512, 0)], 2.0)
            .expect("widened bounds");
        assert!(
            widened.2 - widened.0 >= plain.2 - plain.0 + 16.0,
            "two layer pixels become 16 document pixels at scale 8: {plain:?} vs {widened:?}"
        );
    }

    /// A fractional zoom makes `document * zoom` fractional. The compositor
    /// rejects that document size, so the projection used to fall back to the
    /// synchronous full-resolution composite; the scaled page must be whole
    /// pixels instead.
    #[test]
    fn projection_work_uses_a_whole_pixel_scaled_document() {
        let (mut content, input) = crop_preview_fixture();
        content.width = 1000.0;
        content.height = 500.0;
        let camera = Camera::new(0.0, 0.0, 0.3333).expect("valid camera");
        let projected = projection_work(content, Arc::new(input), (400.0, 300.0), camera)
            .expect("a fractional display scale still projects");
        let (x, y, width, height, image) = projected;
        assert!(width > 0 && height > 0);
        assert!(x + width <= 1000 && y + height <= 500);
        let bytes = image.as_bytes(0).expect("one frame");
        assert!(!bytes.is_empty());
        assert_eq!(bytes.len() % 4, 0);
        assert!(
            bytes.as_chunks::<4>().0.iter().any(|pixel| pixel[3] > 0),
            "the projection carries the layer's opaque pixels"
        );
    }

    /// At half scale the projection samples LOD 1, but the rectangle it covers
    /// in document space must not move: the mip layer is drawn with the
    /// matching larger transform.
    #[test]
    fn projection_work_keeps_the_document_rect_when_it_samples_mips() {
        let (mut content, input) = crop_preview_fixture();
        content.width = 1000.0;
        content.height = 500.0;
        let camera = Camera::new(0.0, 0.0, 0.5).expect("valid camera");
        let (x, y, width, height, image) =
            projection_work(content, Arc::new(input), (600.0, 300.0), camera)
                .expect("a half-scale projection");
        assert_eq!(
            (x, y),
            (0, 0),
            "the whole document projects from the origin"
        );
        assert_eq!(
            (width, height),
            (1000, 500),
            "the document rectangle is unchanged"
        );
        let bytes = image.as_bytes(0).expect("one frame");
        assert!(
            bytes.as_chunks::<4>().0.iter().any(|pixel| pixel[3] > 0),
            "the mip layer still paints"
        );
    }

    #[test]
    fn projection_layer_lod_follows_the_effective_layer_scale() {
        assert_eq!(
            projection_layer_lod(1, 0.5, 0.5, false),
            1,
            "half-size layer at half zoom picks LOD 1"
        );
        assert_eq!(
            projection_layer_lod(1, 0.5, 0.5, true),
            0,
            "an adjusted layer stays on LOD 0"
        );
        assert_eq!(
            projection_layer_lod(1, 1.0, 1.0, false),
            0,
            "a layer already at 1:1 keeps LOD 0"
        );
        assert_eq!(
            projection_layer_lod(1, 0.25, 0.25, false),
            1,
            "never coarser than the viewport level"
        );
        assert_eq!(projection_layer_lod(2, 0.5, 0.5, false), 1);
        assert_eq!(
            projection_layer_lod(0, 0.125, 0.125, false),
            0,
            "a 1:1 projection never samples mips"
        );
        assert_eq!(
            projection_layer_lod(3, 0.2, 0.2, false),
            2,
            "the layer scale can be less aggressive than the viewport"
        );
    }

    fn raster_doc_with_grid(
        width: u32,
        height: u32,
        grid: TileGrid,
        adjustment: Option<photrez_core::document::content::BasicAdjustment>,
    ) -> (PtzDocumentContent, ProjectionInput) {
        use photrez_core::document::content::{BlendMode, LayerType, PtzLayer, Transform2D};

        let layer = PtzLayer {
            id: "preview".to_owned(),
            name: "Preview".to_owned(),
            layer_type: LayerType::Raster,
            visible: true,
            opacity: 1.0,
            locked: false,
            is_background: None,
            lock_transparency: None,
            lock_position: None,
            lock_rotation: None,
            has_adjustments: adjustment.as_ref().map(|_| true),
            basic_adjustment: adjustment,
            resource_id: None,
            blend_mode: BlendMode::Normal,
            transform: Transform2D {
                x: 0.0,
                y: 0.0,
                scale_x: 1.0,
                scale_y: 1.0,
                rotation: 0.0,
                flip_h: false,
                flip_v: false,
            },
            width: f64::from(width),
            height: f64::from(height),
            shape_params: None,
            text_data: None,
            mask: None,
            clipping_mask: None,
        };
        let content = PtzDocumentContent {
            id: "crop-preview-lod".to_owned(),
            name: "Crop preview LOD".to_owned(),
            width: f64::from(width),
            height: f64::from(height),
            layers: vec![layer],
            selection: None,
        };
        let input = ProjectionInput {
            layers: vec![ProjectionLayer {
                id: "preview".to_owned(),
                width,
                height,
                epoch: 1,
                state: Arc::new(StateNode::new(grid, 1)),
            }],
            masks: Vec::new(),
        };
        (content, input)
    }

    #[test]
    fn crop_preview_low_zoom_bounds_the_composite_region_on_16k_documents() {
        let mut grid = TileGrid::new(16_384, 16_384);
        let tile_pixels: Vec<u8> = [220, 40, 30, 255]
            .into_iter()
            .cycle()
            .take(256 * 256 * 4)
            .collect();
        grid.write_region(32 * 256, 32 * 256, 256, 256, &tile_pixels);
        let (content, input) = raster_doc_with_grid(16_384, 16_384, grid, None);

        let viewport = (900.0_f32, 700.0_f32);
        let crop = crate::crop_geometry::CropSnapshot {
            frame: [0.0, 0.0, 16_384.0, 16_384.0],
            offset: (12.5, -8.0),
            rotation: 45.0,
        };
        for zoom in [0.01_f32, 0.05_f32, 0.1_f32] {
            let camera = Camera::centred_at(viewport.0, viewport.1, 16_384.0, 16_384.0, zoom)
                .expect("valid camera");
            let plan = crop_preview_source_plan(
                content.width,
                content.height,
                viewport,
                1.0,
                camera,
                crop,
            )
            .expect("source plan");
            assert!(
                plan.effective_scale < 1.0,
                "zoom {zoom} at 1x DPI must scale the source composite"
            );
            let max_edge = (16_384.0 * f64::from(zoom)).ceil() as u32;
            assert!(
                plan.region.width <= max_edge && plan.region.height <= max_edge,
                "zoom {zoom}: region {:?} must stay within display-scaled document edge {max_edge}",
                plan.region
            );
            let composite_bytes = u64::from(plan.region.width) * u64::from(plan.region.height) * 4;
            assert!(
                composite_bytes <= 12 * 1024 * 1024,
                "zoom {zoom}: composite buffer {composite_bytes} bytes must stay far below full 16K (1 GiB)"
            );
        }

        let camera = Camera::centred_at(viewport.0, viewport.1, 16_384.0, 16_384.0, 0.05)
            .expect("valid camera");
        let preview = crop_preview_pixels(&content, &input, viewport, 1.0, camera, crop)
            .expect("16K low-zoom preview");
        assert_eq!((preview.0, preview.1), (900, 700));
        assert!(
            preview
                .2
                .as_chunks::<4>()
                .0
                .iter()
                .any(|pixel| pixel[0] > 150 && pixel[3] == 255),
            "sparse 16K landmark tile must appear in the low-zoom preview"
        );
    }

    #[test]
    fn crop_preview_low_zoom_preserves_alignment_with_rotation_and_offset() {
        let (doc_w, doc_h) = (400_u32, 300_u32);
        let mut rgba = vec![0_u8; (doc_w * doc_h * 4) as usize];
        for y in 0..doc_h {
            for x in 0..doc_w {
                let color = match (x < doc_w / 2, y < doc_h / 2) {
                    (true, true) => [240, 20, 20, 255],
                    (false, true) => [20, 240, 20, 255],
                    (true, false) => [20, 20, 240, 255],
                    (false, false) => [240, 240, 20, 255],
                };
                let index = ((y * doc_w + x) * 4) as usize;
                rgba[index..index + 4].copy_from_slice(&color);
            }
        }
        let grid = TileGrid::from_row_major(doc_w, doc_h, &rgba);
        let (content, input) = raster_doc_with_grid(doc_w, doc_h, grid, None);
        let content_before = content.clone();

        let viewport = (160.0_f32, 120.0_f32);
        let zoom = 0.25_f32;
        let camera = Camera::new(30.0, 20.0, zoom).expect("valid camera");
        let frame = [0.0, 0.0, f64::from(doc_w), f64::from(doc_h)];
        let offset = (10.0, -5.0);
        let apply_region = crate::crop_geometry::crop_apply_region(
            crate::crop_geometry::CropInteraction::Modern,
            frame,
            offset,
            crate::crop_geometry::CropViewport {
                pan_x: f64::from(camera.x),
                pan_y: f64::from(camera.y),
                zoom: f64::from(zoom),
            },
        );
        assert_eq!(apply_region, [-40.0, 20.0, 400.0, 300.0]);

        for window_scale in [1.0_f32, 1.25_f32, 1.5_f32] {
            let plan = crop_preview_source_plan(
                content.width,
                content.height,
                viewport,
                window_scale,
                camera,
                crate::crop_geometry::CropSnapshot {
                    frame,
                    offset,
                    rotation: 90.0,
                },
            )
            .expect("rotated low-zoom plan");
            assert!(plan.effective_scale < 1.0);

            let preview = crop_preview_pixels(
                &content,
                &input,
                viewport,
                window_scale,
                camera,
                crate::crop_geometry::CropSnapshot {
                    frame,
                    offset,
                    rotation: 90.0,
                },
            )
            .expect("rotated low-zoom preview");
            let sample_at = |logical_x: f64, logical_y: f64| -> [u8; 4] {
                let px = ((logical_x * f64::from(window_scale)).floor() as usize)
                    .min(preview.0 as usize - 1);
                let py = ((logical_y * f64::from(window_scale)).floor() as usize)
                    .min(preview.1 as usize - 1);
                let idx = (py * preview.0 as usize + px) * 4;
                [
                    preview.2[idx],
                    preview.2[idx + 1],
                    preview.2[idx + 2],
                    preview.2[idx + 3],
                ]
            };
            let top_left_of_pivot = sample_at(65.0, 40.0);
            assert!(
                top_left_of_pivot[2] > 200
                    && top_left_of_pivot[0] < 40
                    && top_left_of_pivot[3] == 255,
                "scale {window_scale}: 90 deg CW must place blue quadrant top-left of pivot, got {top_left_of_pivot:?}"
            );
            let outside = sample_at(2.0, 2.0);
            assert_eq!(
                outside,
                [0, 0, 0, 0],
                "scale {window_scale}: pixels outside document bounds must stay transparent"
            );
        }
        assert_eq!(content, content_before);
    }

    #[test]
    fn crop_preview_high_dpi_keeps_unscaled_path_when_effective_scale_reaches_one() {
        let (doc_w, doc_h) = (20_u32, 20_u32);
        let rgba: Vec<u8> = (0..doc_h)
            .flat_map(|y| {
                (0..doc_w).flat_map(move |x| {
                    let red = if (x + y) % 2 == 0 { 255 } else { 0 };
                    [red, 0, 0, 255]
                })
            })
            .collect();
        let grid = TileGrid::from_row_major(doc_w, doc_h, &rgba);
        let (content, input) = raster_doc_with_grid(doc_w, doc_h, grid, None);

        let viewport = (10.0_f32, 10.0_f32);
        let camera = Camera::new(0.0, 0.0, 0.5).expect("valid camera");
        let crop = crate::crop_geometry::CropSnapshot {
            frame: [0.0, 0.0, f64::from(doc_w), f64::from(doc_h)],
            offset: (0.0, 0.0),
            rotation: 0.0,
        };
        let plan_2x =
            crop_preview_source_plan(content.width, content.height, viewport, 2.0, camera, crop)
                .expect("2x DPI plan");
        assert_eq!(plan_2x.effective_scale, 1.0);
        assert_eq!((plan_2x.scale_x, plan_2x.scale_y), (1.0, 1.0));

        let plan_125 =
            crop_preview_source_plan(content.width, content.height, viewport, 1.25, camera, crop)
                .expect("1.25x DPI plan");
        assert!((plan_125.effective_scale - 0.625).abs() < 1e-9);

        let preview = crop_preview_pixels(&content, &input, viewport, 2.0, camera, crop)
            .expect("2x DPI preview");
        assert_eq!((preview.0, preview.1), (20, 20));
        assert_eq!(
            &preview.2[0..4],
            &[255, 0, 0, 255],
            "2x DPI at 50% zoom must preserve 1:1 physical pixel sharpness"
        );
        assert_eq!(&preview.2[4..8], &[0, 0, 0, 255]);
    }

    #[test]
    fn crop_preview_low_zoom_adjusted_layer_stays_bounded_with_accurate_color() {
        let (doc_w, doc_h) = (1000_u32, 800_u32);
        let rgba: Vec<u8> = [100, 120, 140, 255]
            .into_iter()
            .cycle()
            .take((doc_w * doc_h * 4) as usize)
            .collect();
        let grid = TileGrid::from_row_major(doc_w, doc_h, &rgba);
        let adjustment = photrez_core::document::content::BasicAdjustment {
            brightness: 0.25,
            contrast: 0.2,
            saturation: 0.0,
        };
        let (content, input) = raster_doc_with_grid(doc_w, doc_h, grid, Some(adjustment));

        let viewport = (120.0_f32, 100.0_f32);
        let camera = Camera::new(10.0, 10.0, 0.1).expect("valid camera");
        let crop = crate::crop_geometry::CropSnapshot {
            frame: [0.0, 0.0, f64::from(doc_w), f64::from(doc_h)],
            offset: (0.0, 0.0),
            rotation: 0.0,
        };
        let plan =
            crop_preview_source_plan(content.width, content.height, viewport, 1.0, camera, crop)
                .expect("adjusted low-zoom plan");
        assert!(
            (plan.effective_scale - f64::from(0.1_f32)).abs() < 1e-9,
            "effective_scale {} must match zoom * window_scale",
            plan.effective_scale
        );
        assert!(
            plan.region.width <= 102 && plan.region.height <= 82,
            "adjusted layer composite region {:?} must stay viewport-bounded at low zoom",
            plan.region
        );
        let mut scaled_probe = content.clone();
        assert!(
            scale_content_to_display(&mut scaled_probe, &input, plan.scale_x, plan.scale_y)
                .is_empty(),
            "adjusted layers must stay on LOD 0"
        );

        let reference =
            photrez_core::render::compositor::composite_layers_in_region_with_font_data(
                &content,
                &input,
                Some(crate::INTER),
                photrez_core::render::compositor::CompositeRegion {
                    x: 500,
                    y: 400,
                    width: 1,
                    height: 1,
                },
            )
            .expect("LOD 0 adjusted reference");
        let preview = crop_preview_pixels(&content, &input, viewport, 1.0, camera, crop)
            .expect("adjusted low-zoom preview");
        let center_idx = (50 * preview.0 as usize + 60) * 4;
        let actual = &preview.2[center_idx..center_idx + 4];
        for channel in 0..4 {
            assert!(
                actual[channel].abs_diff(reference.pixels[channel]) <= 1,
                "channel {channel}: preview {actual:?} must match adjusted LOD 0 color {:?}",
                reference.pixels
            );
        }
    }

    #[test]
    fn crop_preview_low_zoom_keeps_isotropic_scale_for_rotated_layers_on_extreme_aspect_docs() {
        let rgba: Vec<u8> = [20, 220, 40, 255]
            .into_iter()
            .cycle()
            .take(10 * 1000 * 4)
            .collect();
        let grid = TileGrid::from_row_major(10, 1000, &rgba);
        let (mut content, input) = raster_doc_with_grid(10, 1000, grid, None);
        content.width = 1000.0;
        content.height = 10.0;
        content.layers[0].transform.x = 495.0;
        content.layers[0].transform.y = -495.0;
        content.layers[0].transform.rotation = 90.0;

        let viewport = (60.0_f32, 10.0_f32);
        let camera = Camera::new(5.0, 5.0, 0.05).expect("valid camera");
        let crop = crate::crop_geometry::CropSnapshot {
            frame: [0.0, 0.0, 1000.0, 10.0],
            offset: (0.0, 0.0),
            rotation: 0.0,
        };
        let plan =
            crop_preview_source_plan(content.width, content.height, viewport, 1.0, camera, crop)
                .expect("extreme-aspect plan");
        assert_eq!(plan.scale_x, plan.effective_scale);
        assert_eq!(plan.scale_y, plan.effective_scale);
        assert_eq!(
            (plan.scaled_width, plan.scaled_height),
            (
                (1000.0 * f64::from(0.05_f32)).ceil(),
                (10.0 * f64::from(0.05_f32)).ceil()
            )
        );

        let preview = crop_preview_pixels(&content, &input, viewport, 1.0, camera, crop)
            .expect("extreme-aspect rotated layer preview");
        for screen_x in [7_usize, 30, 52] {
            let idx = (5 * preview.0 as usize + screen_x) * 4;
            let pixel = &preview.2[idx..idx + 4];
            assert!(
                pixel[1] > 180 && pixel[3] >= 120,
                "screen x={screen_x} must preserve rotated layer coverage without axis distortion, got {pixel:?}"
            );
        }
    }
}
