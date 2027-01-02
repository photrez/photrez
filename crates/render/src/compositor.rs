//! CPU compositor for the document layer stack.
//!
//! Covers raster, shape, and text layers, content order (first = top),
//! visibility, opacity, all twelve blend modes, and the existing transforms.
//! A visible unsupported layer is rejected rather than silently skipped.
//!
//! Each test golden was recorded before this module existed, so the pinned bytes
//! are independent of this implementation. Source-over draws the layer array from
//! last to first.

use super::{shape, text};
use crate::input::RenderInput;
use photrez_document::content::{
    BlendMode, DocumentView, LayerMaskMeta, LayerType, PtzDocumentContent, PtzLayer, Transform2D,
};
use photrez_document::layer_params::BasicAdjustment;
use photrez_raster::kernel::{BasicAdjustmentKernel, apply_basic_adjustment};
use photrez_raster::mask::MaskGrid;
use photrez_raster::state_node::TileGrid;
use std::borrow::{Borrow, Cow};
use std::fmt;

/// A composited document image in row-major RGBA order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompositedRgba {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

/// A document-space rectangle requested from the CPU compositor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CompositeRegion {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

/// A row-major RGBA composite clipped to `region` in document coordinates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompositedRegionRgba {
    pub document_width: u32,
    pub document_height: u32,
    pub region: CompositeRegion,
    pub pixels: Vec<u8>,
}

/// Why the supported layer stack could not be composited. Every failure names
/// the layer it came from so the host can report which content is unsupported.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompositeError {
    ZeroDocumentDimension,
    DocumentSizeOverflow,
    UnsupportedLayerType { layer_id: String },
    UnsupportedTransform { layer_id: String },
    UnsupportedLayerDimension { layer_id: String },
    InvalidOpacity { layer_id: String },
    MissingPixels { layer_id: String },
    PixelDimensionMismatch { layer_id: String },
    InvalidShape { layer_id: String },
    InvalidText { layer_id: String },
}

impl fmt::Display for CompositeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ZeroDocumentDimension => {
                write!(formatter, "document dimensions must be positive integers")
            }
            Self::DocumentSizeOverflow => write!(formatter, "document size overflows memory"),
            Self::UnsupportedLayerType { layer_id } => {
                write!(formatter, "layer {layer_id} has an unsupported type")
            }
            Self::UnsupportedTransform { layer_id } => {
                write!(formatter, "layer {layer_id} has a non-finite transform")
            }
            Self::UnsupportedLayerDimension { layer_id } => {
                write!(formatter, "layer {layer_id} has an invalid size")
            }
            Self::InvalidOpacity { layer_id } => {
                write!(formatter, "layer {layer_id} has a non-finite opacity")
            }
            Self::MissingPixels { layer_id } => {
                write!(formatter, "layer {layer_id} has no canonical pixels")
            }
            Self::PixelDimensionMismatch { layer_id } => {
                write!(formatter, "layer {layer_id} pixels do not match its size")
            }
            Self::InvalidShape { layer_id } => {
                write!(formatter, "layer {layer_id} has invalid shape data")
            }
            Self::InvalidText { layer_id } => {
                write!(formatter, "layer {layer_id} has invalid text data")
            }
        }
    }
}

impl std::error::Error for CompositeError {}

/// Composite with the host's bundled font registered for text layers.
///
/// Text layers name the face the application embeds; without this data the
/// lookup falls back to whatever the machine has installed.
pub fn composite_layers_with_font_data(
    content: &PtzDocumentContent,
    pixels: &dyn RenderInput,
    font_data: Option<&[u8]>,
) -> Result<CompositedRgba, CompositeError> {
    composite_document_with_font_data(
        content.width,
        content.height,
        &content.layers,
        pixels,
        font_data,
    )
}

/// Composite a borrowed live-document view with the host's font registered.
pub fn composite_view_with_font_data(
    view: DocumentView<'_>,
    pixels: &dyn RenderInput,
    font_data: Option<&[u8]>,
) -> Result<CompositedRgba, CompositeError> {
    composite_document_with_font_data(view.width, view.height, view.layers, pixels, font_data)
}

fn composite_document_with_font_data<L: Borrow<PtzLayer>>(
    document_width: f64,
    document_height: f64,
    layers: &[L],
    pixels: &dyn RenderInput,
    font_data: Option<&[u8]>,
) -> Result<CompositedRgba, CompositeError> {
    let (width, height) = document_dimensions(document_width, document_height)?;
    let output = composite_document_in_region_with_font_data(
        document_width,
        document_height,
        layers,
        pixels,
        font_data,
        CompositeRegion {
            x: 0,
            y: 0,
            width,
            height,
        },
    )?;
    Ok(CompositedRgba {
        width,
        height,
        pixels: output.pixels,
    })
}

/// Composite with the system font stack only.
pub fn composite_layers(
    content: &PtzDocumentContent,
    pixels: &dyn RenderInput,
) -> Result<CompositedRgba, CompositeError> {
    composite_layers_with_font_data(content, pixels, None)
}

/// Composite the layer stack into a clipped document-space region; the returned region and
/// row-major straight RGBA8 pixels describe the intersection with the document bounds.
pub fn composite_layers_in_region_with_font_data(
    content: &PtzDocumentContent,
    pixels: &dyn RenderInput,
    font_data: Option<&[u8]>,
    region: CompositeRegion,
) -> Result<CompositedRegionRgba, CompositeError> {
    composite_document_in_region_with_font_data(
        content.width,
        content.height,
        &content.layers,
        pixels,
        font_data,
        region,
    )
}

/// Composite a borrowed live-document view into a clipped region.
pub fn composite_view_in_region_with_font_data(
    view: DocumentView<'_>,
    pixels: &dyn RenderInput,
    font_data: Option<&[u8]>,
    region: CompositeRegion,
) -> Result<CompositedRegionRgba, CompositeError> {
    composite_document_in_region_with_font_data(
        view.width,
        view.height,
        view.layers,
        pixels,
        font_data,
        region,
    )
}

fn composite_document_in_region_with_font_data<L: Borrow<PtzLayer>>(
    document_width: f64,
    document_height: f64,
    layers: &[L],
    pixels: &dyn RenderInput,
    font_data: Option<&[u8]>,
    region: CompositeRegion,
) -> Result<CompositedRegionRgba, CompositeError> {
    composite_document_in_region_with_workers(
        document_width,
        document_height,
        layers,
        pixels,
        font_data,
        region,
        parallel_workers(region),
    )
}

/// More bands than this stop paying for their spawn cost.
const MAX_WORKERS: usize = 8;
/// Below this area one band is cheaper than a thread split.
const PARALLEL_MIN_PIXELS: u64 = 65_536;
/// Extra layer-space margin a bilinear sample can reach past a destination pixel.
const SAMPLE_MARGIN: f64 = 2.0;

fn parallel_workers(region: CompositeRegion) -> usize {
    let area = u64::from(region.width) * u64::from(region.height);
    if area < PARALLEL_MIN_PIXELS {
        return 1;
    }
    std::thread::available_parallelism()
        .map(|count| count.get())
        .unwrap_or(1)
        .min(MAX_WORKERS)
        .min(region.height as usize)
        .max(1)
}

/// The read-only form of one layer's pixels: contiguous rows, or the sparse
/// tile grid the document stores.
enum LayerSource<'a> {
    Rows(Cow<'a, [u8]>),
    Tiles { grid: &'a TileGrid, lod: u32 },
}

struct ResolvedMask<'a> {
    grid: Option<&'a MaskGrid>,
    uniform: bool,
    width: u32,
    height: u32,
    default_value: u8,
    inverted: bool,
    transform: &'a Transform2D,
    exact_offsets: Option<(i64, i64)>,
}

impl<'a> ResolvedMask<'a> {
    fn from_layer(meta: &'a LayerMaskMeta, grid: Option<&'a MaskGrid>) -> Option<Self> {
        if !meta.enabled {
            return None;
        }
        let uniform = grid.is_none_or(MaskGrid::is_uniform);
        let exact_offsets = exact_layer_offsets(&meta.transform);
        Some(Self {
            grid,
            uniform,
            width: meta.width,
            height: meta.height,
            default_value: meta.default_value,
            inverted: meta.inverted,
            transform: &meta.transform,
            exact_offsets,
        })
    }

    fn effective_default(&self) -> u8 {
        if self.inverted {
            255 - self.default_value
        } else {
            self.default_value
        }
    }

    fn is_fully_hidden(&self) -> bool {
        self.uniform && self.effective_default() == 0
    }

    fn is_identity(&self) -> bool {
        self.uniform && self.effective_default() == 255
    }

    fn sample(&self, doc_x: usize, doc_y: usize) -> u8 {
        let raw = if let Some(grid) = self.grid {
            if self.uniform || self.width == 0 || self.height == 0 {
                self.default_value
            } else if let Some((ox, oy)) = self.exact_offsets {
                let mx = doc_x as i64 - ox;
                let my = doc_y as i64 - oy;
                if mx >= 0 && my >= 0 && (mx as u32) < self.width && (my as u32) < self.height {
                    let lx = if self.transform.flip_h {
                        self.width - 1 - mx as u32
                    } else {
                        mx as u32
                    };
                    let ly = if self.transform.flip_v {
                        self.height - 1 - my as u32
                    } else {
                        my as u32
                    };
                    grid.pixel_at(lx, ly)
                } else {
                    self.default_value
                }
            } else {
                sample_transformed_mask_point(
                    grid,
                    self.width,
                    self.height,
                    self.default_value,
                    self.transform,
                    doc_x as f64 + 0.5,
                    doc_y as f64 + 0.5,
                )
            }
        } else {
            self.default_value
        };
        if self.inverted { 255 - raw } else { raw }
    }
}

/// Sample a layer mask at a document-space point using the compositor's exact transform and bilinear rule.
pub fn sample_mask_at_doc_point(
    meta: &LayerMaskMeta,
    grid: Option<&MaskGrid>,
    uniform: bool,
    doc_x: f64,
    doc_y: f64,
) -> u8 {
    let raw = if let Some(grid) = grid {
        if uniform || meta.width == 0 || meta.height == 0 {
            meta.default_value
        } else {
            sample_transformed_mask_point(
                grid,
                meta.width,
                meta.height,
                meta.default_value,
                &meta.transform,
                doc_x,
                doc_y,
            )
        }
    } else {
        meta.default_value
    };
    if meta.inverted { 255 - raw } else { raw }
}

fn sample_transformed_mask_point(
    grid: &MaskGrid,
    mask_w: u32,
    mask_h: u32,
    default_value: u8,
    transform: &Transform2D,
    doc_x: f64,
    doc_y: f64,
) -> u8 {
    let width = f64::from(mask_w);
    let height = f64::from(mask_h);
    let sx = transform.scale_x * if transform.flip_h { -1.0 } else { 1.0 };
    let sy = transform.scale_y * if transform.flip_v { -1.0 } else { 1.0 };
    if sx == 0.0 || sy == 0.0 {
        return default_value;
    }
    let cx = transform.x + (width * transform.scale_x.abs()) / 2.0;
    let cy = transform.y + (height * transform.scale_y.abs()) / 2.0;
    let theta = transform.rotation.to_radians();
    let (sin, cos) = theta.sin_cos();
    let rx = doc_x - cx;
    let ry = doc_y - cy;
    let local_x = rx * cos + ry * sin;
    let local_y = -rx * sin + ry * cos;
    let u = local_x / sx + width / 2.0;
    let v = local_y / sy + height / 2.0;
    if u < 0.0 || u >= width || v < 0.0 || v >= height {
        return default_value;
    }
    let sample_x = (u - 0.5).clamp(0.0, width - 1.0);
    let sample_y = (v - 0.5).clamp(0.0, height - 1.0);
    let x0 = sample_x.floor() as u32;
    let y0 = sample_y.floor() as u32;
    let x1 = (x0 + 1).min(mask_w - 1);
    let y1 = (y0 + 1).min(mask_h - 1);
    let fx = sample_x - f64::from(x0);
    let fy = sample_y - f64::from(y0);
    let p00 = f64::from(grid.pixel_at(x0, y0));
    let p10 = f64::from(grid.pixel_at(x1, y0));
    let p01 = f64::from(grid.pixel_at(x0, y1));
    let p11 = f64::from(grid.pixel_at(x1, y1));
    let top = p00 + (p10 - p00) * fx;
    let bottom = p01 + (p11 - p01) * fx;
    (top + (bottom - top) * fy).round().clamp(0.0, 255.0) as u8
}

/// One resolved layer: its source pixels read once from `RenderInput`, plus the
/// geometry and blend parameters every band reuses.
struct ResolvedLayer<'a> {
    source: LayerSource<'a>,
    width: usize,
    height: usize,
    transform: Cow<'a, Transform2D>,
    opacity: u32,
    blend_mode: &'a BlendMode,
    adjustment: Option<&'a BasicAdjustment>,
    exact_offsets: Option<(i64, i64)>,
    bounds: Option<(f64, f64, f64, f64)>,
    mask: Option<ResolvedMask<'a>>,
    has_clipped_children: bool,
    clipped_to_base: bool,
}

#[allow(clippy::too_many_arguments)] // the public seam's record plus the test-visible worker count
fn composite_document_in_region_with_workers<L: Borrow<PtzLayer>>(
    document_width: f64,
    document_height: f64,
    layers: &[L],
    pixels: &dyn RenderInput,
    font_data: Option<&[u8]>,
    region: CompositeRegion,
    workers: usize,
) -> Result<CompositedRegionRgba, CompositeError> {
    let (document_width, document_height) = document_dimensions(document_width, document_height)?;
    let x = region.x.min(document_width);
    let y = region.y.min(document_height);
    let right = region.x.saturating_add(region.width).min(document_width);
    let bottom = region.y.saturating_add(region.height).min(document_height);
    let clipped = CompositeRegion {
        x,
        y,
        width: right.saturating_sub(x),
        height: bottom.saturating_sub(y),
    };
    let byte_len = (clipped.width as usize)
        .checked_mul(clipped.height as usize)
        .and_then(|length| length.checked_mul(4))
        .ok_or(CompositeError::DocumentSizeOverflow)?;
    let mut out = vec![0u8; byte_len];
    if clipped.width == 0 || clipped.height == 0 {
        return Ok(CompositedRegionRgba {
            document_width,
            document_height,
            region: clipped,
            pixels: out,
        });
    }

    // Resolve the visible stack once on this thread: `RenderInput` is read
    // here only, and every band shares the resulting plain slices.
    let resolved = resolve_layers(layers, pixels, font_data, clipped)?;
    let row_bytes = clipped.width as usize * 4;
    let band_rows = (clipped.height as usize).div_ceil(workers.max(1));
    if workers > 1 && band_rows < clipped.height as usize {
        let results = std::thread::scope(|scope| {
            let handles: Vec<_> = out
                .chunks_mut(band_rows * row_bytes)
                .enumerate()
                .map(|(index, band)| {
                    let band_region = CompositeRegion {
                        x: clipped.x,
                        y: clipped.y + (index * band_rows) as u32,
                        width: clipped.width,
                        height: (band.len() / row_bytes) as u32,
                    };
                    let resolved = &resolved;
                    scope.spawn(move || composite_band(band, band_region, resolved))
                })
                .collect();
            handles
                .into_iter()
                .map(|handle| handle.join())
                .collect::<Vec<_>>()
        });
        for joined in results {
            if let Err(payload) = joined {
                std::panic::resume_unwind(payload);
            }
        }
    } else {
        composite_band(&mut out, clipped, &resolved);
    }

    Ok(CompositedRegionRgba {
        document_width,
        document_height,
        region: clipped,
        pixels: out,
    })
}

enum ClipBaseState {
    Hidden,
    Visible(usize),
}

fn resolve_layers<'a, L: Borrow<PtzLayer>>(
    layers: &'a [L],
    pixels: &'a dyn RenderInput,
    font_data: Option<&[u8]>,
    region: CompositeRegion,
) -> Result<Vec<ResolvedLayer<'a>>, CompositeError> {
    let mut resolved: Vec<ResolvedLayer<'a>> = Vec::new();
    let mut base_state: Option<ClipBaseState> = None;

    for layer in layers.iter().rev() {
        let layer: &'a PtzLayer = layer.borrow();
        let is_clipped = layer.is_clipped();
        if !layer.visible || layer.opacity <= 0.0 {
            if !is_clipped {
                base_state = Some(ClipBaseState::Hidden);
            }
            continue;
        }
        if is_clipped && matches!(base_state, Some(ClipBaseState::Hidden)) {
            continue;
        }
        if !layer.opacity.is_finite() {
            return Err(CompositeError::InvalidOpacity {
                layer_id: layer.id.clone(),
            });
        }
        if !matches!(
            layer.layer_type,
            LayerType::Raster | LayerType::Shape | LayerType::Text
        ) {
            return Err(CompositeError::UnsupportedLayerType {
                layer_id: layer.id.clone(),
            });
        }
        if !transform_is_finite(&layer.transform) {
            return Err(CompositeError::UnsupportedTransform {
                layer_id: layer.id.clone(),
            });
        }

        let mask = if let Some(meta) = layer.mask.as_ref() {
            if meta.enabled {
                if !transform_is_finite(&meta.transform) {
                    return Err(CompositeError::UnsupportedTransform {
                        layer_id: layer.id.clone(),
                    });
                }
                let grid = pixels.layer_mask(&layer.id).map(|m| m.grid);
                let resolved_mask = ResolvedMask::from_layer(meta, grid);
                if resolved_mask
                    .as_ref()
                    .is_some_and(ResolvedMask::is_fully_hidden)
                {
                    if !is_clipped {
                        base_state = Some(ClipBaseState::Hidden);
                    }
                    continue;
                }
                resolved_mask.filter(|m| !m.is_identity())
            } else {
                None
            }
        } else {
            None
        };

        let clipped_to_base = if is_clipped {
            if let Some(ClipBaseState::Visible(base_idx)) = base_state {
                resolved[base_idx].has_clipped_children = true;
                true
            } else {
                false
            }
        } else {
            false
        };

        if layer.layer_type == LayerType::Raster
            && let Some(region_pixels) =
                pixels.layer_region(&layer.id, region.x, region.y, region.width, region.height)
        {
            if region_pixels.width == 0
                || region_pixels.height == 0
                || f64::from(region_pixels.x) + f64::from(region_pixels.width) > layer.width
                || f64::from(region_pixels.y) + f64::from(region_pixels.height) > layer.height
            {
                return Err(CompositeError::PixelDimensionMismatch {
                    layer_id: layer.id.clone(),
                });
            }
            let expected_len = (region_pixels.width as usize)
                .checked_mul(region_pixels.height as usize)
                .and_then(|length| length.checked_mul(4))
                .ok_or(CompositeError::DocumentSizeOverflow)?;
            if region_pixels.pixels.len() != expected_len {
                return Err(CompositeError::PixelDimensionMismatch {
                    layer_id: layer.id.clone(),
                });
            }
            let adjustment = layer
                .basic_adjustment
                .as_ref()
                .filter(|adjustment| !adjustment_is_zero(adjustment));
            let source = match adjustment {
                Some(adjustment) => Cow::Owned(apply_basic_adjustment(
                    region_pixels.pixels,
                    adjustment.brightness,
                    adjustment.contrast,
                    adjustment.saturation,
                )),
                None => Cow::Borrowed(region_pixels.pixels),
            };
            // The region stands in as a smaller layer placed by the same transform.
            let transform = region_override_transform(
                &layer.transform,
                layer.width,
                layer.height,
                CompositeRegion {
                    x: region_pixels.x,
                    y: region_pixels.y,
                    width: region_pixels.width,
                    height: region_pixels.height,
                },
            );
            let exact_offsets = if is_exact_axis_aligned(&transform) {
                match (integer_offset(transform.x), integer_offset(transform.y)) {
                    (Some(x), Some(y)) => Some((x, y)),
                    _ => None,
                }
            } else {
                None
            };
            let bounds = if exact_offsets.is_some() {
                None
            } else {
                transformed_bounds(
                    region_pixels.width as usize,
                    region_pixels.height as usize,
                    &transform,
                )
            };
            let idx = resolved.len();
            resolved.push(ResolvedLayer {
                source: LayerSource::Rows(source),
                width: region_pixels.width as usize,
                height: region_pixels.height as usize,
                transform: Cow::Owned(transform),
                opacity: opacity_alpha(layer.opacity),
                blend_mode: &layer.blend_mode,
                adjustment: None,
                exact_offsets,
                bounds,
                mask,
                has_clipped_children: false,
                clipped_to_base,
            });
            if !is_clipped {
                base_state = Some(ClipBaseState::Visible(idx));
            }
            continue;
        }
        // Shape and Text sources rasterize their whole bitmap; reject by cheap
        // bounds before paying for pixels outside the requested region. A Text
        // bound is an over-estimate, and a rotated estimate pivots about a
        // different centre than the real ink, so rotated Text keeps the exact
        // path.
        let cheap_bounds_are_conservative =
            layer.layer_type != LayerType::Text || layer.transform.rotation == 0.0;
        if cheap_bounds_are_conservative
            && matches!(layer.layer_type, LayerType::Shape | LayerType::Text)
            && let Some((candidate_width, candidate_height)) =
                cheap_source_dimensions(layer, font_data)
        {
            let exact_offsets = exact_layer_offsets(&layer.transform);
            let bounds = exact_offsets.is_none().then(|| {
                transformed_bounds(
                    candidate_width as usize,
                    candidate_height as usize,
                    &layer.transform,
                )
            });
            let bounds = bounds.flatten();
            if !layer_intersects_region(
                candidate_width,
                candidate_height,
                region,
                exact_offsets,
                bounds,
            ) {
                if !is_clipped {
                    base_state = Some(ClipBaseState::Hidden);
                }
                continue;
            }
        }
        let exact_offsets = exact_layer_offsets(&layer.transform);
        let (width, height, source) = layer_source(layer, pixels, font_data)?;
        if width == 0 && height == 0 {
            if !is_clipped {
                base_state = Some(ClipBaseState::Hidden);
            }
            continue;
        }
        // A tile-backed layer with no stored tile is transparent everywhere;
        // skip it without visiting a pixel.
        if let LayerSource::Tiles { grid, .. } = &source
            && grid.tile_count() == 0
        {
            if !is_clipped {
                base_state = Some(ClipBaseState::Hidden);
            }
            continue;
        }
        let bounds = if exact_offsets.is_some() {
            None
        } else {
            transformed_bounds(width as usize, height as usize, &layer.transform)
        };
        let idx = resolved.len();
        resolved.push(ResolvedLayer {
            source,
            width: width as usize,
            height: height as usize,
            transform: Cow::Borrowed(&layer.transform),
            opacity: opacity_alpha(layer.opacity),
            blend_mode: &layer.blend_mode,
            adjustment: layer.basic_adjustment.as_ref(),
            exact_offsets,
            bounds,
            mask,
            has_clipped_children: false,
            clipped_to_base,
        });
        if !is_clipped {
            base_state = Some(ClipBaseState::Visible(idx));
        }
    }
    Ok(resolved)
}

struct ClipTarget<'a> {
    record_base_alpha: Option<&'a mut [u8]>,
    clip_alpha: Option<&'a [u8]>,
}

fn composite_band(out: &mut [u8], region: CompositeRegion, layers: &[ResolvedLayer<'_>]) {
    let mut clip_alpha: Option<Vec<u8>> = None;
    for layer in layers {
        if !layer.clipped_to_base {
            clip_alpha = None;
        }
        let intersects = layer_intersects_region(
            layer.width as u32,
            layer.height as u32,
            region,
            layer.exact_offsets,
            layer.bounds,
        );
        if layer.has_clipped_children {
            let mut base_alpha = vec![0u8; region.width as usize * region.height as usize];
            if intersects {
                let target = ClipTarget {
                    record_base_alpha: Some(&mut base_alpha),
                    clip_alpha: None,
                };
                if layer.exact_offsets.is_some() {
                    composite_exact(out, region, layer, target);
                } else {
                    composite_transformed(out, region, layer, target);
                }
            }
            clip_alpha = Some(base_alpha);
            continue;
        }
        if !intersects {
            continue;
        }
        let target = ClipTarget {
            record_base_alpha: None,
            clip_alpha: if layer.clipped_to_base {
                clip_alpha.as_deref()
            } else {
                None
            },
        };
        if layer.exact_offsets.is_some() {
            composite_exact(out, region, layer, target);
        } else {
            composite_transformed(out, region, layer, target);
        }
    }
}

/// True when the adjustment would leave every byte unchanged.
fn adjustment_is_zero(adjustment: &BasicAdjustment) -> bool {
    adjustment.brightness == 0.0 && adjustment.contrast == 0.0 && adjustment.saturation == 0.0
}

/// The contiguous rows one band can read, adjusted once over the crop only,
/// with the crop width. A full-layer crop keeps the source buffer without a
/// copy.
fn rows_crop<'l>(
    layer: &'l ResolvedLayer<'_>,
    source: &'l [u8],
    x: usize,
    y: usize,
    width: usize,
    height: usize,
) -> Option<(usize, Cow<'l, [u8]>)> {
    if width == 0 || height == 0 {
        return None;
    }
    let right = x.checked_add(width)?;
    let bottom = y.checked_add(height)?;
    if right > layer.width || bottom > layer.height {
        return None;
    }
    let adjustment = layer
        .adjustment
        .filter(|adjustment| !adjustment_is_zero(adjustment));
    if x == 0 && y == 0 && width == layer.width && height == layer.height {
        return Some((
            width,
            match adjustment {
                Some(adjustment) => Cow::Owned(apply_basic_adjustment(
                    source,
                    adjustment.brightness,
                    adjustment.contrast,
                    adjustment.saturation,
                )),
                None => Cow::Borrowed(source),
            },
        ));
    }
    let mut crop = Vec::with_capacity(width.checked_mul(height)?.checked_mul(4)?);
    for row in y..bottom {
        let start = (row * layer.width + x) * 4;
        let end = start + width * 4;
        crop.extend_from_slice(source.get(start..end)?);
    }
    if let Some(adjustment) = adjustment {
        crop = apply_basic_adjustment(
            &crop,
            adjustment.brightness,
            adjustment.contrast,
            adjustment.saturation,
        );
    }
    Some((width, Cow::Owned(crop)))
}

fn exact_layer_offsets(transform: &Transform2D) -> Option<(i64, i64)> {
    if !is_exact_axis_aligned(transform) {
        return None;
    }
    match (integer_offset(transform.x), integer_offset(transform.y)) {
        (Some(x), Some(y)) => Some((x, y)),
        _ => None,
    }
}

/// The bitmap size a Shape/Text source will rasterize to, when it is known
/// without allocating pixels: exact for Shape, an upper bound for Text.
fn cheap_source_dimensions(layer: &PtzLayer, font_data: Option<&[u8]>) -> Option<(u32, u32)> {
    match layer.layer_type {
        LayerType::Shape => shape::shape_bitmap_dimensions(layer.shape_params.as_ref()?).ok(),
        LayerType::Text => {
            let data = layer.text_data.as_ref()?;
            if data.content.is_empty() {
                return Some((1, 1));
            }
            text::text_bitmap_dimensions_bound(data, font_data)
        }
        _ => None,
    }
}

fn layer_source<'a>(
    layer: &PtzLayer,
    pixels: &'a dyn RenderInput,
    font_data: Option<&[u8]>,
) -> Result<(u32, u32, LayerSource<'a>), CompositeError> {
    match layer.layer_type {
        LayerType::Raster => {
            let (width, height) = layer_dimensions(layer)?;
            if width == 0 && height == 0 {
                return Ok((width, height, LayerSource::Rows(Cow::Borrowed(&[]))));
            }
            if let Some(tiles) = pixels.layer_tiles(&layer.id) {
                if tiles.width != width || tiles.height != height {
                    return Err(CompositeError::PixelDimensionMismatch {
                        layer_id: layer.id.clone(),
                    });
                }
                return Ok((
                    width,
                    height,
                    LayerSource::Tiles {
                        grid: tiles.grid,
                        lod: tiles.lod,
                    },
                ));
            }
            let source =
                pixels
                    .layer_pixels(&layer.id)
                    .ok_or_else(|| CompositeError::MissingPixels {
                        layer_id: layer.id.clone(),
                    })?;
            if source.width != width || source.height != height {
                return Err(CompositeError::PixelDimensionMismatch {
                    layer_id: layer.id.clone(),
                });
            }
            let expected_len = (width as usize)
                .checked_mul(height as usize)
                .and_then(|length| length.checked_mul(4))
                .ok_or(CompositeError::DocumentSizeOverflow)?;
            if source.pixels.len() != expected_len {
                return Err(CompositeError::PixelDimensionMismatch {
                    layer_id: layer.id.clone(),
                });
            }
            Ok((
                width,
                height,
                LayerSource::Rows(Cow::Borrowed(source.pixels)),
            ))
        }
        LayerType::Shape => {
            let params =
                layer
                    .shape_params
                    .as_ref()
                    .ok_or_else(|| CompositeError::InvalidShape {
                        layer_id: layer.id.clone(),
                    })?;
            let bitmap =
                shape::rasterize_shape(params).map_err(|_| CompositeError::InvalidShape {
                    layer_id: layer.id.clone(),
                })?;
            Ok((
                bitmap.width,
                bitmap.height,
                LayerSource::Rows(Cow::Owned(bitmap.pixels)),
            ))
        }
        LayerType::Text => {
            let data = layer
                .text_data
                .as_ref()
                .ok_or_else(|| CompositeError::InvalidText {
                    layer_id: layer.id.clone(),
                })?;
            // A fresh text session starts with empty `content`; the layer
            // paints nothing until the first glyph arrives.
            if data.content.is_empty() {
                return Ok((1, 1, LayerSource::Rows(Cow::Owned(vec![0, 0, 0, 0]))));
            }
            let bitmap = text::rasterize_text(data, font_data, 1.0).map_err(|_| {
                CompositeError::InvalidText {
                    layer_id: layer.id.clone(),
                }
            })?;
            Ok((
                bitmap.width,
                bitmap.height,
                LayerSource::Rows(Cow::Owned(bitmap.pixels)),
            ))
        }
        _ => Err(CompositeError::UnsupportedLayerType {
            layer_id: layer.id.clone(),
        }),
    }
}

fn document_dimensions(width: f64, height: f64) -> Result<(u32, u32), CompositeError> {
    let width = integer_dimension(width).ok_or(CompositeError::ZeroDocumentDimension)?;
    let height = integer_dimension(height).ok_or(CompositeError::ZeroDocumentDimension)?;
    if (width == 0) != (height == 0) {
        return Err(CompositeError::ZeroDocumentDimension);
    }
    Ok((width, height))
}

fn layer_dimensions(layer: &PtzLayer) -> Result<(u32, u32), CompositeError> {
    let width = integer_dimension(layer.width).ok_or_else(|| {
        CompositeError::UnsupportedLayerDimension {
            layer_id: layer.id.clone(),
        }
    })?;
    let height = integer_dimension(layer.height).ok_or_else(|| {
        CompositeError::UnsupportedLayerDimension {
            layer_id: layer.id.clone(),
        }
    })?;
    if (width == 0) != (height == 0) {
        return Err(CompositeError::UnsupportedLayerDimension {
            layer_id: layer.id.clone(),
        });
    }
    Ok((width, height))
}

fn integer_dimension(value: f64) -> Option<u32> {
    if value.is_finite() && value >= 0.0 && value.fract() == 0.0 && value <= u32::MAX as f64 {
        Some(value as u32)
    } else {
        None
    }
}

fn is_exact_axis_aligned(transform: &Transform2D) -> bool {
    transform.scale_x == 1.0 && transform.scale_y == 1.0 && transform.rotation == 0.0
}

fn transform_is_finite(transform: &Transform2D) -> bool {
    transform.x.is_finite()
        && transform.y.is_finite()
        && transform.scale_x.is_finite()
        && transform.scale_y.is_finite()
        && transform.rotation.is_finite()
}

fn integer_offset(value: f64) -> Option<i64> {
    if value.is_finite()
        && value.fract() == 0.0
        && value >= i64::MIN as f64
        && value <= i64::MAX as f64
    {
        Some(value as i64)
    } else {
        None
    }
}

fn layer_intersects_region(
    layer_width: u32,
    layer_height: u32,
    region: CompositeRegion,
    exact_offsets: Option<(i64, i64)>,
    bounds: Option<(f64, f64, f64, f64)>,
) -> bool {
    if let Some((offset_x, offset_y)) = exact_offsets {
        let Some(right) = offset_x.checked_add(layer_width as i64) else {
            return false;
        };
        let Some(bottom) = offset_y.checked_add(layer_height as i64) else {
            return false;
        };
        let region_right = region.x.saturating_add(region.width) as i64;
        let region_bottom = region.y.saturating_add(region.height) as i64;
        return offset_x < region_right
            && offset_y < region_bottom
            && right > region.x as i64
            && bottom > region.y as i64;
    }

    let Some((min_x, min_y, max_x, max_y)) = bounds else {
        return false;
    };
    let left = (min_x.floor() - 1.0).max(0.0);
    let top = (min_y.floor() - 1.0).max(0.0);
    let right = max_x.ceil() + 1.0;
    let bottom = max_y.ceil() + 1.0;
    let region_right = region.x.saturating_add(region.width) as f64;
    let region_bottom = region.y.saturating_add(region.height) as f64;
    left < region_right
        && top < region_bottom
        && right > region.x as f64
        && bottom > region.y as f64
}

fn transformed_bounds(
    layer_width: usize,
    layer_height: usize,
    transform: &Transform2D,
) -> Option<(f64, f64, f64, f64)> {
    let width = layer_width as f64;
    let height = layer_height as f64;
    let sx = transform.scale_x * if transform.flip_h { -1.0 } else { 1.0 };
    let sy = transform.scale_y * if transform.flip_v { -1.0 } else { 1.0 };
    if sx == 0.0 || sy == 0.0 {
        return None;
    }
    let cx = transform.x + (width * transform.scale_x.abs()) / 2.0;
    let cy = transform.y + (height * transform.scale_y.abs()) / 2.0;
    let theta = transform.rotation.to_radians();
    let cos = theta.cos();
    let sin = theta.sin();
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for (corner_x, corner_y) in [(0.0, 0.0), (width, 0.0), (0.0, height), (width, height)] {
        let local_x = (corner_x - width / 2.0) * sx;
        let local_y = (corner_y - height / 2.0) * sy;
        let x = cx + local_x * cos - local_y * sin;
        let y = cy + local_x * sin + local_y * cos;
        min_x = min_x.min(x);
        min_y = min_y.min(y);
        max_x = max_x.max(x);
        max_y = max_y.max(y);
    }
    [min_x, min_y, max_x, max_y]
        .into_iter()
        .all(f64::is_finite)
        .then_some((min_x, min_y, max_x, max_y))
}

/// Re-centre the layer transform on a layer-local region so its pixels map identically.
fn region_override_transform(
    transform: &Transform2D,
    layer_width: f64,
    layer_height: f64,
    region: CompositeRegion,
) -> Transform2D {
    let region_width = f64::from(region.width);
    let region_height = f64::from(region.height);
    let center_x = transform.x + layer_width * transform.scale_x.abs() / 2.0;
    let center_y = transform.y + layer_height * transform.scale_y.abs() / 2.0;
    let theta = transform.rotation.to_radians();
    let (sin, cos) = theta.sin_cos();
    let flip_x = if transform.flip_h { -1.0 } else { 1.0 };
    let flip_y = if transform.flip_v { -1.0 } else { 1.0 };
    let shift_x = f64::from(region.x) + (region_width - layer_width) / 2.0;
    let shift_y = f64::from(region.y) + (region_height - layer_height) / 2.0;
    let local_x = shift_x * transform.scale_x * flip_x;
    let local_y = shift_y * transform.scale_y * flip_y;
    let region_center_x = center_x + local_x * cos - local_y * sin;
    let region_center_y = center_y + local_x * sin + local_y * cos;
    Transform2D {
        x: region_center_x - region_width * transform.scale_x.abs() / 2.0,
        y: region_center_y - region_height * transform.scale_y.abs() / 2.0,
        ..transform.clone()
    }
}

fn composite_exact(
    out: &mut [u8],
    region: CompositeRegion,
    layer: &ResolvedLayer<'_>,
    mut clip: ClipTarget<'_>,
) {
    let layer_width = layer.width;
    let layer_height = layer.height;
    let transform = &*layer.transform;
    let Some((offset_x, offset_y)) = layer.exact_offsets else {
        return;
    };
    let Some(layer_right) = offset_x.checked_add(layer_width as i64) else {
        return;
    };
    let Some(layer_bottom) = offset_y.checked_add(layer_height as i64) else {
        return;
    };
    let left = offset_x.max(region.x as i64).max(0);
    let top = offset_y.max(region.y as i64).max(0);
    let right = layer_right.min(region.x.saturating_add(region.width) as i64);
    let bottom = layer_bottom.min(region.y.saturating_add(region.height) as i64);
    if right <= left || bottom <= top {
        return;
    }

    // The destination rectangle reads one contiguous source rectangle after
    // the flips; adjust only that crop instead of the whole layer.
    let (source_x0, source_x1) = if transform.flip_h {
        (
            layer_width - (right - offset_x) as usize,
            layer_width - (left - offset_x) as usize,
        )
    } else {
        ((left - offset_x) as usize, (right - offset_x) as usize)
    };
    let width = (right - left) as usize;
    let has_mask_or_clip =
        layer.mask.is_some() || clip.record_base_alpha.is_some() || clip.clip_alpha.is_some();
    let kernel = layer
        .adjustment
        .filter(|adjustment| !adjustment_is_zero(adjustment))
        .map(|adjustment| {
            BasicAdjustmentKernel::new(
                adjustment.brightness,
                adjustment.contrast,
                adjustment.saturation,
            )
        });
    match &layer.source {
        LayerSource::Rows(rows) => {
            let (source_y0, source_y1) = if transform.flip_v {
                (
                    layer_height - (bottom - offset_y) as usize,
                    layer_height - (top - offset_y) as usize,
                )
            } else {
                ((top - offset_y) as usize, (bottom - offset_y) as usize)
            };
            let Some((crop_width, source)) = rows_crop(
                layer,
                rows,
                source_x0,
                source_y0,
                source_x1 - source_x0,
                source_y1 - source_y0,
            ) else {
                return;
            };
            for y in top..bottom {
                let layer_y = (y - offset_y) as usize;
                let source_y = (if transform.flip_v {
                    layer_height - 1 - layer_y
                } else {
                    layer_y
                }) - source_y0;
                let region_row_offset = ((y - region.y as i64) as usize * region.width as usize)
                    + (left - region.x as i64) as usize;
                let dst_start = region_row_offset * 4;
                let dst_row = &mut out[dst_start..][..width * 4];
                let src_start = source_y * crop_width * 4;
                let src_row = &source[src_start..][..width * 4];
                if has_mask_or_clip {
                    blend_exact_row_masked(
                        dst_row,
                        src_row,
                        layer,
                        (left as usize, y as usize),
                        region_row_offset,
                        &mut clip,
                    );
                } else {
                    blend_exact_row(dst_row, src_row, layer);
                }
            }
        }
        LayerSource::Tiles { grid, lod } => {
            // Stream one source row at a time: a full-layer composite never
            // materializes the whole layer.
            let mut row = vec![0u8; width * 4];
            for y in top..bottom {
                let layer_y = (y - offset_y) as usize;
                let source_y = if transform.flip_v {
                    layer_height - 1 - layer_y
                } else {
                    layer_y
                };
                grid.read_row_into_lod(
                    *lod,
                    source_x0 as u32,
                    source_y as u32,
                    width as u32,
                    &mut row,
                );
                if let Some(kernel) = &kernel {
                    kernel.apply(&mut row);
                }
                let region_row_offset = ((y - region.y as i64) as usize * region.width as usize)
                    + (left - region.x as i64) as usize;
                let dst_start = region_row_offset * 4;
                let dst_row = &mut out[dst_start..][..width * 4];
                if has_mask_or_clip {
                    blend_exact_row_masked(
                        dst_row,
                        &row,
                        layer,
                        (left as usize, y as usize),
                        region_row_offset,
                        &mut clip,
                    );
                } else {
                    blend_exact_row(dst_row, &row, layer);
                }
            }
        }
    }
}

fn blend_exact_row_masked(
    dst_row: &mut [u8],
    src_row: &[u8],
    layer: &ResolvedLayer<'_>,
    doc_origin: (usize, usize),
    region_row_offset: usize,
    clip: &mut ClipTarget<'_>,
) {
    let dst_chunks = dst_row.as_chunks_mut::<4>().0;
    let src_chunks = src_row.as_chunks::<4>().0;
    let count = dst_chunks.len().min(src_chunks.len());
    for col in 0..count {
        let mut src = if layer.transform.flip_h {
            src_chunks[count - 1 - col]
        } else {
            src_chunks[col]
        };
        if let Some(mask) = &layer.mask {
            let mask_val = mask.sample(doc_origin.0 + col, doc_origin.1);
            src[3] = div255(src[3] as u32 * mask_val as u32) as u8;
        }
        let region_idx = region_row_offset + col;
        if let Some(base_buf) = clip.record_base_alpha.as_deref_mut()
            && let Some(slot) = base_buf.get_mut(region_idx)
        {
            *slot = div255(src[3] as u32 * layer.opacity) as u8;
        }
        if let Some(clip_buf) = clip.clip_alpha {
            let clip_val = clip_buf.get(region_idx).copied().unwrap_or(0);
            if clip_val == 0 {
                continue;
            }
            src[3] = div255(src[3] as u32 * clip_val as u32) as u8;
        }
        if src[3] == 0 {
            continue;
        }
        source_over(&mut dst_chunks[col], src, layer.opacity, layer.blend_mode);
    }
}

/// Blend one already-oriented source row into the destination row.
fn blend_exact_row(dst_row: &mut [u8], src_row: &[u8], layer: &ResolvedLayer<'_>) {
    let normal = matches!(layer.blend_mode, BlendMode::Normal);
    let opaque_opacity = layer.opacity == 255;
    if normal && opaque_opacity {
        let all_opaque = src_row
            .as_chunks::<4>()
            .0
            .iter()
            .all(|pixel| pixel[3] == 255);
        if all_opaque && !layer.transform.flip_h {
            dst_row.copy_from_slice(src_row);
        } else if layer.transform.flip_h {
            for (dst, src) in dst_row
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip(src_row.as_chunks::<4>().0.iter().rev())
            {
                over_normal_opaque(dst, *src);
            }
        } else {
            for (dst, src) in dst_row
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip(src_row.as_chunks::<4>().0)
            {
                over_normal_opaque(dst, *src);
            }
        }
    } else if layer.transform.flip_h {
        for (dst, src) in dst_row
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(src_row.as_chunks::<4>().0.iter().rev())
        {
            source_over(dst, *src, layer.opacity, layer.blend_mode);
        }
    } else {
        for (dst, src) in dst_row
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(src_row.as_chunks::<4>().0)
        {
            source_over(dst, *src, layer.opacity, layer.blend_mode);
        }
    }
}

/// Source-over for the common case of a normal blend at full opacity: the
/// same arithmetic as [`source_over`] with the mode and opacity work hoisted.
fn over_normal_opaque(dst: &mut [u8; 4], src: [u8; 4]) {
    let sa = src[3] as u32;
    if sa == 0 {
        return;
    }
    if sa == 255 {
        *dst = src;
        return;
    }
    let da = dst[3] as u32;
    let inv = 255 - sa;
    if da == 255 {
        // The output alpha is 255, so the final divide by it is the identity.
        for channel in 0..3 {
            let src_premul = div255(src[channel] as u32 * sa);
            dst[channel] = (src_premul + div255(dst[channel] as u32 * inv)).min(255) as u8;
        }
        dst[3] = 255;
        return;
    }
    let out_a = (sa + div255(da * inv)).min(255);
    for channel in 0..3 {
        let src_premul = div255(src[channel] as u32 * sa);
        let dst_premul = div255(dst[channel] as u32 * da);
        let premul = (src_premul + div255(dst_premul * inv)).min(255);
        dst[channel] = ((premul * 255 + out_a / 2) / out_a).min(255) as u8;
    }
    dst[3] = out_a as u8;
}

fn composite_transformed(
    out: &mut [u8],
    region: CompositeRegion,
    layer: &ResolvedLayer<'_>,
    clip: ClipTarget<'_>,
) {
    let layer_width = layer.width;
    let layer_height = layer.height;
    let transform = &*layer.transform;
    let width = layer_width as f64;
    let height = layer_height as f64;
    let sx = transform.scale_x * if transform.flip_h { -1.0 } else { 1.0 };
    let sy = transform.scale_y * if transform.flip_v { -1.0 } else { 1.0 };
    if sx == 0.0 || sy == 0.0 {
        return;
    }
    let cx = transform.x + (width * transform.scale_x.abs()) / 2.0;
    let cy = transform.y + (height * transform.scale_y.abs()) / 2.0;
    let theta = transform.rotation.to_radians();
    let cos = theta.cos();
    let sin = theta.sin();
    let Some((min_x, min_y, max_x, max_y)) = layer.bounds else {
        return;
    };
    let region_right = region.x.saturating_add(region.width) as f64;
    let region_bottom = region.y.saturating_add(region.height) as f64;
    let x0 = (min_x.floor() - 1.0).max(region.x as f64).max(0.0) as usize;
    let y0 = (min_y.floor() - 1.0).max(region.y as f64).max(0.0) as usize;
    let x1 = (max_x.ceil() + 1.0).min(region_right) as usize;
    let y1 = (max_y.ceil() + 1.0).min(region_bottom) as usize;
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    // A destination pixel whose whole square maps inside the layer covers it
    // fully; its local extents give a cheap conservative test for that.
    let reach = cos.abs() + sin.abs();
    let geometry = SampleGeometry {
        cx,
        cy,
        cos,
        sin,
        sx,
        sy,
        width,
        height,
        extent_u: 0.5 * reach / sx.abs(),
        extent_v: 0.5 * reach / sy.abs(),
    };

    // Source bbox the destination window can sample: inverse-map its corners
    // and keep one bilinear margin. Both source kinds clamp to this bbox, so a
    // tile-backed sample is byte-identical to the row-backed one.
    let (mut min_u, mut min_v) = (f64::INFINITY, f64::INFINITY);
    let (mut max_u, mut max_v) = (f64::NEG_INFINITY, f64::NEG_INFINITY);
    for (corner_x, corner_y) in [(x0, y0), (x1, y0), (x0, y1), (x1, y1)] {
        let rx = corner_x as f64 + 0.5 - cx;
        let ry = corner_y as f64 + 0.5 - cy;
        let u = (rx * cos + ry * sin) / sx + width / 2.0;
        let v = (-rx * sin + ry * cos) / sy + height / 2.0;
        min_u = min_u.min(u);
        min_v = min_v.min(v);
        max_u = max_u.max(u);
        max_v = max_v.max(v);
    }
    let source_x0 = (min_u.floor() - SAMPLE_MARGIN).clamp(0.0, width) as usize;
    let source_y0 = (min_v.floor() - SAMPLE_MARGIN).clamp(0.0, height) as usize;
    let source_x1 = (max_u.ceil() + SAMPLE_MARGIN).clamp(0.0, width) as usize;
    let source_y1 = (max_v.ceil() + SAMPLE_MARGIN).clamp(0.0, height) as usize;
    let (crop_width, crop_height) = (
        source_x1.saturating_sub(source_x0),
        source_y1.saturating_sub(source_y0),
    );
    if crop_width == 0 || crop_height == 0 {
        return;
    }
    let (offset_x, offset_y) = (source_x0 as f64, source_y0 as f64);

    match &layer.source {
        LayerSource::Rows(rows) => {
            let Some((crop_width, source)) =
                rows_crop(layer, rows, source_x0, source_y0, crop_width, crop_height)
            else {
                return;
            };
            composite_sampled_window(
                out,
                region,
                layer,
                (x0, y0, x1, y1),
                &geometry,
                clip,
                |u, v| {
                    sample_bilinear(&source, crop_width, crop_height, u - offset_x, v - offset_y)
                },
            );
        }
        LayerSource::Tiles { grid, lod } => {
            let kernel = layer
                .adjustment
                .filter(|adjustment| !adjustment_is_zero(adjustment))
                .map(|adjustment| {
                    BasicAdjustmentKernel::new(
                        adjustment.brightness,
                        adjustment.contrast,
                        adjustment.saturation,
                    )
                });
            composite_sampled_window(
                out,
                region,
                layer,
                (x0, y0, x1, y1),
                &geometry,
                clip,
                |u, v| {
                    sample_bilinear_from(
                        |x, y| {
                            let pixel = grid.pixel_at_lod(
                                *lod,
                                (source_x0 + x) as u32,
                                (source_y0 + y) as u32,
                            );
                            match &kernel {
                                Some(kernel) => kernel.apply_pixel(pixel),
                                None => pixel,
                            }
                        },
                        crop_width,
                        crop_height,
                        u - offset_x,
                        v - offset_y,
                    )
                },
            );
        }
    }
}

struct SampleGeometry {
    cx: f64,
    cy: f64,
    cos: f64,
    sin: f64,
    sx: f64,
    sy: f64,
    width: f64,
    height: f64,
    extent_u: f64,
    extent_v: f64,
}

#[allow(clippy::too_many_arguments)] // window geometry plus the sampling closure
fn composite_sampled_window(
    out: &mut [u8],
    region: CompositeRegion,
    layer: &ResolvedLayer<'_>,
    (x0, y0, x1, y1): (usize, usize, usize, usize),
    geometry: &SampleGeometry,
    mut clip: ClipTarget<'_>,
    mut sample: impl FnMut(f64, f64) -> [u8; 4],
) {
    let SampleGeometry {
        cx,
        cy,
        cos,
        sin,
        sx,
        sy,
        width,
        height,
        extent_u,
        extent_v,
    } = *geometry;
    for y in y0..y1 {
        let ry = y as f64 + 0.5 - cy;
        // Row terms stay exact: each is one product the per-pixel expression
        // would recompute, and the sum keeps its original order.
        let row_sin = ry * sin;
        let row_cos = ry * cos;
        for x in x0..x1 {
            let rx = x as f64 + 0.5 - cx;
            let local_x = rx * cos + row_sin;
            let local_y = -rx * sin + row_cos;
            let u = local_x / sx + width / 2.0;
            let v = local_y / sy + height / 2.0;
            let covered = if u - extent_u >= 0.0
                && u + extent_u <= width
                && v - extent_v >= 0.0
                && v + extent_v <= height
            {
                1.0
            } else {
                coverage(x, y, width, height, cx, cy, cos, sin, sx, sy)
            };
            if covered <= 0.0 {
                continue;
            }
            let mut src_pixel = sample(u, v);
            let mut alpha = (src_pixel[3] as f64 * covered).round().clamp(0.0, 255.0) as u8;
            if let Some(mask) = &layer.mask {
                let mask_val = mask.sample(x, y);
                alpha = div255(alpha as u32 * mask_val as u32) as u8;
            }
            let region_idx =
                (y - region.y as usize) * region.width as usize + (x - region.x as usize);
            if let Some(base_buf) = clip.record_base_alpha.as_deref_mut()
                && let Some(slot) = base_buf.get_mut(region_idx)
            {
                *slot = div255(alpha as u32 * layer.opacity) as u8;
            }
            if let Some(clip_buf) = clip.clip_alpha {
                let clip_val = clip_buf.get(region_idx).copied().unwrap_or(0);
                if clip_val == 0 {
                    continue;
                }
                alpha = div255(alpha as u32 * clip_val as u32) as u8;
            }
            if alpha == 0 {
                continue;
            }
            src_pixel[3] = alpha;
            let dst = region_idx * 4;
            let Some(dst_pixel) = pixel_at_mut(out, dst) else {
                continue;
            };
            source_over(dst_pixel, src_pixel, layer.opacity, layer.blend_mode);
        }
    }
}

fn pixel_at_mut(bytes: &mut [u8], index: usize) -> Option<&mut [u8; 4]> {
    let end = index.checked_add(4)?;
    bytes.get_mut(index..end)?.try_into().ok()
}

fn sample_bilinear(source: &[u8], width: usize, height: usize, u: f64, v: f64) -> [u8; 4] {
    sample_bilinear_from(
        |x, y| {
            let index = (y * width + x) * 4;
            source[index..index + 4].try_into().unwrap_or([0; 4])
        },
        width,
        height,
        u,
        v,
    )
}

/// Bilinear sample over an arbitrary pixel accessor, with the original
/// arithmetic order preserved so a tile-backed sample is byte-identical to the
/// row-major one.
fn sample_bilinear_from(
    mut pixel: impl FnMut(usize, usize) -> [u8; 4],
    width: usize,
    height: usize,
    u: f64,
    v: f64,
) -> [u8; 4] {
    let x = (u - 0.5).clamp(0.0, (width - 1) as f64);
    let y = (v - 0.5).clamp(0.0, (height - 1) as f64);
    let x0 = x.floor() as usize;
    let y0 = y.floor() as usize;
    let x1 = (x0 + 1).min(width - 1);
    let y1 = (y0 + 1).min(height - 1);
    let fx = x - x0 as f64;
    let fy = y - y0 as f64;
    let mut alpha = 0.0;
    let mut red = 0.0;
    let mut green = 0.0;
    let mut blue = 0.0;
    for (sample_x, sample_y, weight) in [
        (x0, y0, (1.0 - fx) * (1.0 - fy)),
        (x1, y0, fx * (1.0 - fy)),
        (x0, y1, (1.0 - fx) * fy),
        (x1, y1, fx * fy),
    ] {
        if weight <= 0.0 {
            continue;
        }
        let source = pixel(sample_x, sample_y);
        let sample_alpha = source[3] as f64;
        alpha += weight * sample_alpha;
        red += weight * source[0] as f64 * sample_alpha;
        green += weight * source[1] as f64 * sample_alpha;
        blue += weight * source[2] as f64 * sample_alpha;
    }
    if alpha <= 0.0 {
        return [0, 0, 0, 0];
    }
    [
        (red / alpha).round().clamp(0.0, 255.0) as u8,
        (green / alpha).round().clamp(0.0, 255.0) as u8,
        (blue / alpha).round().clamp(0.0, 255.0) as u8,
        alpha.round().clamp(0.0, 255.0) as u8,
    ]
}

#[allow(clippy::too_many_arguments)] // flat inverse-mapping context; a struct would add no validation
fn coverage(
    x: usize,
    y: usize,
    w: f64,
    h: f64,
    cx: f64,
    cy: f64,
    cos: f64,
    sin: f64,
    sx: f64,
    sy: f64,
) -> f64 {
    // Edge alpha follows the smaller of the two per-axis local coverages, not
    // the 2D overlap area. A destination pixel becomes a rotated
    // parallelogram in layer space; its local extents give the two ratios.
    let mut min_u = f64::INFINITY;
    let mut max_u = f64::NEG_INFINITY;
    let mut min_v = f64::INFINITY;
    let mut max_v = f64::NEG_INFINITY;
    for (offset_x, offset_y) in [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)] {
        let rx = x as f64 + offset_x - cx;
        let ry = y as f64 + offset_y - cy;
        let local_x = rx * cos + ry * sin;
        let local_y = -rx * sin + ry * cos;
        let u = local_x / sx + w / 2.0;
        let v = local_y / sy + h / 2.0;
        min_u = min_u.min(u);
        max_u = max_u.max(u);
        min_v = min_v.min(v);
        max_v = max_v.max(v);
    }
    let span_u = (max_u - min_u).max(f64::EPSILON);
    let span_v = (max_v - min_v).max(f64::EPSILON);
    let overlap_u = (max_u.min(w) - min_u.max(0.0)).max(0.0);
    let overlap_v = (max_v.min(h) - min_v.max(0.0)).max(0.0);
    (overlap_u / span_u).min(overlap_v / span_v).clamp(0.0, 1.0)
}

fn opacity_alpha(opacity: f64) -> u32 {
    ((opacity.clamp(0.0, 1.0) * 255.0).round() as u32).min(255)
}

/// Straight-alpha source-over with a premultiplied 8-bit rounding at each step.
///
/// 50% blue over opaque red resolves to 127/128, the split the pinned
/// source-over golden checks. The premultiplied intermediate and the rounding
/// at each step are what reproduce it.
fn source_over(dst: &mut [u8; 4], src: [u8; 4], opacity: u32, mode: &BlendMode) {
    let sa = div255(src[3] as u32 * opacity);
    if sa == 0 {
        return;
    }
    if matches!(mode, BlendMode::Normal) {
        if sa == 255 {
            *dst = src;
            return;
        }
        let da = dst[3] as u32;
        let inv = 255 - sa;
        let out_a = (sa + div255(da * inv)).min(255);
        for channel in 0..3 {
            let src_premul = div255(src[channel] as u32 * sa);
            let dst_premul = div255(dst[channel] as u32 * da);
            let premul = (src_premul + div255(dst_premul * inv)).min(255);
            dst[channel] = ((premul * 255 + out_a / 2) / out_a).min(255) as u8;
        }
        dst[3] = out_a as u8;
        return;
    }
    let da = dst[3] as u32;
    let inv = 255 - sa;
    let out_a = (sa + div255(da * inv)).min(255);
    if out_a == 0 {
        *dst = [0, 0, 0, 0];
        return;
    }
    let da_ratio = da as f64 / 255.0;
    for channel in 0..3 {
        let cb = dst[channel] as f64 / 255.0;
        let cs = src[channel] as f64 / 255.0;
        let blended = blend_channel(mode, cb, cs).clamp(0.0, 1.0);
        let cs_prime = ((1.0 - da_ratio) * cs + da_ratio * blended).clamp(0.0, 1.0);
        let cs_prime = (cs_prime * 255.0).round() as u32;
        let src_premul = div255(cs_prime * sa);
        let dst_premul = div255(dst[channel] as u32 * da);
        let premul = (src_premul + div255(dst_premul * inv)).min(255);
        dst[channel] = ((premul * 255 + out_a / 2) / out_a).min(255) as u8;
    }
    dst[3] = out_a as u8;
}

/// W3C compositing blend functions over non-premultiplied channels.
///
/// The captured pipeline blends in premultiplied 8-bit, so a blend case that
/// lands on a rounding boundary can differ by one channel unit.
fn blend_channel(mode: &BlendMode, cb: f64, cs: f64) -> f64 {
    match mode {
        BlendMode::Normal => cs,
        BlendMode::Multiply => cb * cs,
        BlendMode::Screen => cb + cs - cb * cs,
        BlendMode::Overlay => hard_light(cs, cb),
        BlendMode::Darken => cb.min(cs),
        BlendMode::Lighten => cb.max(cs),
        BlendMode::ColorDodge => {
            if cb <= 0.0 {
                0.0
            } else if cs >= 1.0 {
                1.0
            } else {
                (cb / (1.0 - cs)).min(1.0)
            }
        }
        BlendMode::ColorBurn => {
            if cb >= 1.0 {
                1.0
            } else if cs <= 0.0 {
                0.0
            } else {
                1.0 - ((1.0 - cb) / cs).min(1.0)
            }
        }
        BlendMode::SoftLight => {
            if cs <= 0.5 {
                cb - (1.0 - 2.0 * cs) * cb * (1.0 - cb)
            } else {
                let d = if cb <= 0.25 {
                    ((16.0 * cb - 12.0) * cb + 4.0) * cb
                } else {
                    cb.sqrt()
                };
                cb + (2.0 * cs - 1.0) * (d - cb)
            }
        }
        BlendMode::HardLight => hard_light(cb, cs),
        BlendMode::Difference => (cb - cs).abs(),
        BlendMode::Exclusion => cb + cs - 2.0 * cb * cs,
    }
}

fn hard_light(cb: f64, cs: f64) -> f64 {
    if cs <= 0.5 {
        2.0 * cb * cs
    } else {
        1.0 - 2.0 * (1.0 - cb) * (1.0 - cs)
    }
}

fn div255(value: u32) -> u32 {
    (value + 127) / 255
}

#[cfg(test)]
mod tests;
