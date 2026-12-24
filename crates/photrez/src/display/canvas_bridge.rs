//! The canvas display seam: converts `photrez-core` render/pixel output into
//! GPUI paint calls. Nothing else in this crate paints the canvas.
//!
//! Must not: run on a non-UI thread, mutate the document, or be bypassed -
//! this module is the only sanctioned path from core pixels to the screen.
//!
//! ## What this module owns
//!
//! - The RGBA8 -> GPUI conversion. GPUI's `RenderImage` stores **BGRA** bytes
//!   (both of GPUI's own producers swap before `Frame::new`:
//!   `elements/img.rs`, `svg_renderer.rs`), so the swap happens once, here.
//! - The page placement: the viewport fit formula and the page size it
//!   produced for a default document, pinned against the recorded canvas
//!   capture (the
//!   800x600 page draws as a 701x525.75 box at x=40, y=71.125 inside the
//!   781x668 crop: `min((w-80)/dw, (h-80)/dh)` clamped to `[0.05, 10]`,
//!   centered).
//! - Refusing invalid input as defined behaviour, never a panic.
//!
//! ## Dirty updates
//!
//! The display is a fixed 512 px tile grid (core patches remain 256 px; the
//! display grid is a paint granularity, not a pixel-store contract). Each tile
//! owns an immutable `RenderImage`; `update_region` rebuilds only the tiles
//! intersecting a dirty rectangle, and unchanged tiles keep their atlas
//! entries. Every tile is painted through the same `paint_image` seam; GPUI
//! batches polychrome sprites per atlas texture.
//!
//! A live edit uses a small patch overlay instead of rebuilding a whole tile:
//! `push_patch` adds an immutable image for the exact dirty rectangle, painted
//! after the base tiles, and `commit_patches` folds the overlay into the base
//! tiles in one frame. `update_region` is the base-tile path and refuses to run
//! while patches are pending. The caller must evict every retired texture (see
//! `update_region`, `commit_patches` and `into_textures`); the app's brush path
//! and the `measure-frames` bench are the dirty-path callers.
//!
//! ## What deliberately is not here yet
//!
//! - Pan, zoom and the animated fit: gpui-kit ships no image viewer,
//!   so the viewport is ours; this landing implements only the default
//!   fit placement.
//! - The 32px blurred shadow under the page: this paint path has no blur
//!   primitive, so the artboard ships with its 1px border and 1px ring only.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::prelude::*;
use gpui_kit::{
    BorderStyle, Bounds, Corners, PathBuilder, Pixels, Point, RenderImage, canvas, fill, hsla,
    outline, point, px, size,
};

use crate::tokens::color;
use ants::{animated_canvas, painted_ants, painted_ants_ellipse};
pub use camera::*;
pub(crate) use navigator::*;
use painted::*;
pub use tiles::*;

/// Product bound for one document edge - the mirror of `photrez-core`'s
/// private `MAX_CANVAS_DIM` (`crates/core/src/document.rs`), which the
/// document dialog's validation contract also enforces.
pub const MAX_CANVAS_DIM: u32 = 16384;

/// One checkerboard cell, in screen pixels.
pub const CHECKER_CELL: f32 = 8.;
/// Checker cell greys, sampled from the measured checkerboard
/// (0.78 and 0.55 relative luminance).
pub const CHECKER_LIGHT: [u8; 4] = [199, 199, 199, 255];
pub const CHECKER_DARK: [u8; 4] = [140, 140, 140, 255];

/// Why a frame was refused. Refusal draws nothing; it is never a panic.
#[derive(Debug, PartialEq, Eq)]
pub enum FrameError {
    /// A zero edge has nothing to display.
    ZeroDimension,
    /// An edge is beyond [`MAX_CANVAS_DIM`].
    TooLarge { width: u32, height: u32 },
    /// The buffer length is not `width * height * 4`.
    LengthMismatch { expected: usize, got: usize },
    /// The dirty rectangle is not fully inside the document.
    RegionOutside {
        x: u32,
        y: u32,
        width: u32,
        height: u32,
    },
    /// A base-tile update arrived while a live patch overlay still had pixels
    /// that were not committed to the base tiles.
    PendingPatches,
    /// An exact commit or base update arrived while a scaled preview overlay
    /// was still displayed.
    PendingPreviews,
    /// A preview upsert region would split an existing preview patch.
    PreviewRegionSplitsPatch {
        x: u32,
        y: u32,
        width: u32,
        height: u32,
    },
    /// The requested display tile size was zero.
    ZeroTileSize,
}

/// Side length of one document display tile. Core's pixel store uses 256 px
/// patches; the display grid is deliberately 512 px because the warm 4096 run
/// showed better frame pacing/fewer sprites at 512 than at 256 (the dirty
/// upload is the patch overlay, not this tile). The tiles are document-space,
/// not screen-space, so a window resize or DPI change only changes their
/// destination rectangles.
pub const TILE_SIZE: u32 = 512;

struct Tile {
    rect: TileRect,
    /// CPU copy in GPUI's BGRA order, retained so an update can rebuild only
    /// the tiles it touches.
    bgra: Vec<u8>,
    image: Arc<RenderImage>,
}

/// One uncommitted dirty rectangle painted over the base tiles. The CPU copy is
/// retained only until `commit_patches` folds it into the base tiles.
struct Patch {
    rect: TileRect,
    bgra: Vec<u8>,
    image: Arc<RenderImage>,
}

/// One scaled live-preview rectangle. The image is preview-sized while the
/// rect is document-space; the display scales the image into the destination.
/// It is display-only and is never folded into the base tiles.
struct PreviewPatch {
    rect: TileRect,
    image: Arc<RenderImage>,
    /// The patch is a full composite of its rectangle, so it replaces the base
    /// pixels under it instead of blending over them. An eraser preview needs
    /// this: its transparent pixels must show the checkerboard, not old ink.
    replaces_base: bool,
}

/// Build one GPUI image from RGBA8 pixels.
pub(crate) fn image_from_rgba(
    width: u32,
    height: u32,
    rgba: Vec<u8>,
) -> Result<Arc<RenderImage>, FrameError> {
    let expected = width as usize * height as usize * 4;
    if rgba.len() != expected {
        return Err(FrameError::LengthMismatch {
            expected,
            got: rgba.len(),
        });
    }
    let mut bgra = rgba;
    for pixel in bgra.as_chunks_mut::<4>().0.iter_mut() {
        pixel.swap(0, 2);
    }
    render_image(width, height, bgra)
}

fn render_image(width: u32, height: u32, bgra: Vec<u8>) -> Result<Arc<RenderImage>, FrameError> {
    let expected = width as usize * height as usize * 4;
    let got = bgra.len();
    let buffer = ::image::ImageBuffer::from_raw(width, height, bgra)
        .ok_or(FrameError::LengthMismatch { expected, got })?;
    Ok(Arc::new(RenderImage::new(vec![::image::Frame::new(
        buffer,
    )])))
}

/// RGBA bytes to a displayable image; `RenderImage` stores BGRA.
pub(crate) fn render_image_from_rgba(
    width: u32,
    height: u32,
    rgba: &[u8],
) -> Option<Arc<RenderImage>> {
    if rgba.len() != width as usize * height as usize * 4 {
        return None;
    }
    let bgra = rgba
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|pixel| [pixel[2], pixel[1], pixel[0], pixel[3]])
        .collect();
    render_image(width, height, bgra).ok()
}

/// A validated, displayable base-tile set plus an optional live patch overlay.
///
/// Each base tile is an immutable GPUI snapshot. [`CanvasImage::update_region`]
/// replaces only the tiles intersecting a dirty rectangle;
/// [`CanvasImage::push_patch`] adds a small live overlay without touching the
/// base; [`CanvasImage::commit_patches`] folds the overlay into the base;
/// [`CanvasImage::into_textures`] releases every tile and patch texture when the
/// whole snapshot is replaced. The caller owns atlas eviction: pass every
/// returned texture to `Window::drop_image` before the next paint.
pub struct CanvasImage {
    width: u32,
    height: u32,
    tile_size: u32,
    tiles: Vec<Tile>,
    patches: Vec<Patch>,
    preview_patches: Vec<PreviewPatch>,
    pub(crate) projection: Option<Projection>,
    crop_preview: Option<Arc<RenderImage>>,
}

#[derive(Clone)]
pub(crate) struct Projection {
    pub(crate) rect: TileRect,
    pub(crate) image: Arc<RenderImage>,
}

mod ants;
mod camera;
mod image;
mod navigator;
mod paint_list;
mod painted;
mod tiles;
mod tool_cursor_paint;
pub(crate) fn base_images(canvas_image: &CanvasImage) -> Vec<(TileRect, Arc<RenderImage>)> {
    paint_list::base_images(canvas_image)
}

#[cfg_attr(not(test), allow(dead_code))]
#[cfg(test)]
pub(crate) fn display_images(canvas_image: &CanvasImage) -> Vec<(TileRect, Arc<RenderImage>)> {
    paint_list::display_images(canvas_image)
}

/// A 34x34 layer thumbnail: nearest-sample the sparse grid into a BGRA
/// `RenderImage` for the row. Non-raster or empty layers return `None`.
pub(crate) fn thumbnail_image_from_grid(
    width: u32,
    height: u32,
    grid: &photrez_core::raster::state_node::TileGrid,
    edge: u32,
) -> Option<Arc<RenderImage>> {
    render_image(
        edge,
        edge,
        thumbnail_bgra_from_grid(width, height, grid, edge)?,
    )
    .ok()
}

/// Sample an RGBA bitmap into an `edge`x`edge` thumbnail.
pub(crate) fn thumbnail_image_from_rgba(
    width: u32,
    height: u32,
    rgba: &[u8],
    edge: u32,
) -> Option<Arc<RenderImage>> {
    render_image(
        edge,
        edge,
        thumbnail_bgra_from_rgba(width, height, rgba, edge)?,
    )
    .ok()
}

fn thumbnail_bgra_from_rgba(width: u32, height: u32, rgba: &[u8], edge: u32) -> Option<Vec<u8>> {
    if width == 0 || height == 0 || edge == 0 || rgba.len() < width as usize * height as usize * 4 {
        return None;
    }
    let mut bgra = vec![0u8; edge as usize * edge as usize * 4];
    for y in 0..edge {
        let src_y = (y as u64 * height as u64 / edge as u64) as usize;
        for x in 0..edge {
            let src_x = (x as u64 * width as u64 / edge as u64) as usize;
            let source = (src_y * width as usize + src_x) * 4;
            let destination = (y as usize * edge as usize + x as usize) * 4;
            bgra[destination] = rgba[source + 2];
            bgra[destination + 1] = rgba[source + 1];
            bgra[destination + 2] = rgba[source];
            bgra[destination + 3] = rgba[source + 3];
        }
    }
    Some(bgra)
}

fn thumbnail_bgra_from_grid(
    width: u32,
    height: u32,
    grid: &photrez_core::raster::state_node::TileGrid,
    edge: u32,
) -> Option<Vec<u8>> {
    if width == 0 || height == 0 || edge == 0 {
        return None;
    }
    let mut bgra = vec![0u8; edge as usize * edge as usize * 4];
    for y in 0..edge {
        let src_y = (y as u64 * height as u64 / edge as u64) as u32;
        for x in 0..edge {
            let src_x = (x as u64 * width as u64 / edge as u64) as u32;
            let [red, green, blue, alpha] = grid.pixel_at(src_x, src_y);
            let dst = ((y as usize * edge as usize) + x as usize) * 4;
            bgra[dst] = blue;
            bgra[dst + 1] = green;
            bgra[dst + 2] = red;
            bgra[dst + 3] = alpha;
        }
    }
    Some(bgra)
}

/// Converts an element-relative placement origin into the window coordinates
/// `paint_image` works in: its destination rect is placed and clipped in
/// window space (`window.rs`: the visible region is
/// `bounds.intersect(&image_bounds)`), so the element's own origin is added
/// once, here, at the paint call.
fn page_origin(bounds_origin_x: f32, bounds_origin_y: f32, x: f32, y: f32) -> (f32, f32) {
    (bounds_origin_x + x, bounds_origin_y + y)
}

/// Snaps one page-relative edge to the device-pixel grid. A zero or non-finite
/// scale is passed through; callers already reject non-finite placements.
pub(crate) fn snap_edge(value: f32, scale: f32) -> f32 {
    if !value.is_finite() || !scale.is_finite() || scale <= 0. {
        return value;
    }
    (value * scale).round() / scale
}

/// The page rectangle snapped to the device-pixel grid shared by CPU and GPU paint.
pub(crate) fn snapped_page_rect(
    page_x: f32,
    page_y: f32,
    page_w: f32,
    page_h: f32,
    scale: f32,
) -> (f32, f32, f32, f32) {
    let left = snap_edge(page_x, scale);
    let top = snap_edge(page_y, scale);
    let right = snap_edge(page_x + page_w, scale);
    let bottom = snap_edge(page_y + page_h, scale);
    (left, top, (right - left).max(0.), (bottom - top).max(0.))
}

/// Destination rectangle for one tile. The page placement stays continuous, but
/// both sides of every shared boundary are snapped from the same expression, so
/// adjacent tiles land on the same device pixel instead of leaving a seam.
#[allow(clippy::too_many_arguments)] // the placement inputs are a record; a struct would only rename them
fn tile_destination(
    page_x: f32,
    page_y: f32,
    page_w: f32,
    page_h: f32,
    doc_w: f32,
    doc_h: f32,
    tile: TileRect,
    scale: f32,
) -> Option<(f32, f32, f32, f32)> {
    if !page_x.is_finite()
        || !page_y.is_finite()
        || !page_w.is_finite()
        || !page_h.is_finite()
        || !doc_w.is_finite()
        || !doc_h.is_finite()
        || page_w <= 0.
        || page_h <= 0.
        || doc_w <= 0.
        || doc_h <= 0.
    {
        return None;
    }
    let left = snap_edge(page_x + page_w * (tile.x as f32 / doc_w), scale);
    let right = snap_edge(
        page_x + page_w * ((tile.x + tile.width) as f32 / doc_w),
        scale,
    );
    let top = snap_edge(page_y + page_h * (tile.y as f32 / doc_h), scale);
    let bottom = snap_edge(
        page_y + page_h * ((tile.y + tile.height) as f32 / doc_h),
        scale,
    );
    let width = right - left;
    let height = bottom - top;
    if !width.is_finite() || !height.is_finite() || width <= 0. || height <= 0. {
        return None;
    }
    Some((left, top, width, height))
}

/// The `(clip, image bounds)` pair for one preview overlay paint. An eraser
/// mask shows the checker at its natural size, clipped to the patch; a normal
/// preview maps its image onto the tile and clips to the canvas.
fn preview_paint_rects(
    tile: Bounds<Pixels>,
    page: Bounds<Pixels>,
    bounds: Bounds<Pixels>,
    replaces_base: bool,
) -> (Bounds<Pixels>, Bounds<Pixels>) {
    if replaces_base {
        (tile.intersect(&page).intersect(&bounds), bounds)
    } else {
        (bounds, tile)
    }
}

/// The document viewport: paints the checkerboard, the base tiles, then any
/// live patch overlays, through the single `paint_image` seam.
///
/// The element takes the canvas slot's geometry (flex_1, min_h 0) and its own
/// background; prepaint resolves the camera (or fit) placement from the
/// element's own bounds, paint snaps every image edge to the shared
/// device-pixel grid and issues one paint call per tile/patch. GPUI batches
/// polychrome sprites per atlas texture, so the image count does not imply one
/// GPU draw call per tile.
pub fn canvas_element(canvas_image: &CanvasImage) -> impl IntoElement {
    canvas_element_inner(
        canvas_image,
        None,
        None,
        None,
        CanvasOverlay::default(),
        None,
    )
}

/// The display seam with its laid-out bounds published to `bounds` and the
/// live camera applied. `None` keeps the animated-fit contract: the placement
/// is recomputed from the element bounds every frame.
///
/// The checker cache is shared across frames so the screen-space pattern is
/// rebuilt only when the viewport size changes; the caller owns atlas eviction
/// for the replaced image (the paint pass drops it through `Window`).
pub(crate) fn canvas_element_with_bounds(
    canvas_image: &CanvasImage,
    bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    camera: Option<Camera>,
    checker: Option<Rc<RefCell<CheckerCache>>>,
    overlay: CanvasOverlay,
    gpu_present: Option<crate::display::gpu_viewport::GpuPresent>,
) -> impl IntoElement {
    canvas_element_inner(
        canvas_image,
        Some(bounds),
        camera,
        checker,
        overlay,
        gpu_present,
    )
}

/// One cached screen-space checkerboard image, keyed by logical viewport size.
#[derive(Default)]
pub(crate) struct CheckerCache {
    entry: Option<(u32, u32, Arc<RenderImage>)>,
}

impl CheckerCache {
    /// The checkerboard for one viewport size, plus the cached image it replaced.
    fn image_for(
        &mut self,
        width: f32,
        height: f32,
    ) -> Option<(Arc<RenderImage>, Option<Arc<RenderImage>>)> {
        let width = width.ceil();
        let height = height.ceil();
        if !width.is_finite() || !height.is_finite() || width < 1. || height < 1. {
            return None;
        }
        let width = (width as u32).min(MAX_CANVAS_DIM);
        let height = (height as u32).min(MAX_CANVAS_DIM);
        if let Some((w, h, image)) = &self.entry
            && (*w, *h) == (width, height)
        {
            return Some((Arc::clone(image), None));
        }
        let cell = CHECKER_CELL.max(1.) as u32;
        let mut bgra = vec![0u8; width as usize * height as usize * 4];
        for y in 0..height {
            for x in 0..width {
                let light = ((x / cell) + (y / cell)).is_multiple_of(2);
                let color = if light { CHECKER_LIGHT } else { CHECKER_DARK };
                let offset = ((y as usize * width as usize) + x as usize) * 4;
                bgra[offset] = color[2];
                bgra[offset + 1] = color[1];
                bgra[offset + 2] = color[0];
                bgra[offset + 3] = color[3];
            }
        }
        let image = render_image(width, height, bgra).ok()?;
        let replaced = self
            .entry
            .replace((width, height, Arc::clone(&image)))
            .map(|(_, _, old)| old);
        Some((image, replaced))
    }
}

fn canvas_element_inner(
    canvas_image: &CanvasImage,
    bounds_sink: Option<Rc<Cell<Option<Bounds<Pixels>>>>>,
    camera: Option<Camera>,
    checker: Option<Rc<RefCell<CheckerCache>>>,
    overlay: CanvasOverlay,
    gpu_present: Option<crate::display::gpu_viewport::GpuPresent>,
) -> impl IntoElement {
    // The shared paint list decides which page images paint and in what
    // order, so the main canvas paints the viewport projection exactly where
    // the projection already replaces stale base tiles.
    let images: Vec<(TileRect, Arc<RenderImage>)> = paint_list::display_images(canvas_image);
    let previews = paint_list::preview_overlays(canvas_image);
    let crop_preview = overlay
        .crop_preview_active
        .then(|| canvas_image.crop_preview.clone())
        .flatten();
    // Chrome hides only once a crop preview is presented: CPU bitmap or GPU frame.
    let gpu_crop_presented = overlay.crop_transform_active && gpu_present.is_some();
    let crop_presented = crop_preview.is_some() || gpu_crop_presented;
    // A crop preview replaces the page, and the GPU texture already includes
    // every visible layer, so only one of the two paths paints.
    let gpu_present = gpu_present.filter(|_| crop_preview.is_none());
    let doc_w = canvas_image.width as f32;
    let doc_h = canvas_image.height as f32;
    let bounds_sink = bounds_sink.clone();
    let animate_ants = overlay.selection.is_some();
    let ants_phase = Rc::new(Cell::new(0.0_f32));
    let paint_phase = Rc::clone(&ants_phase);
    let element = canvas(
        move |bounds, _window, _cx| {
            if let Some(sink) = &bounds_sink {
                sink.set(Some(bounds));
            }
            camera_placement(
                bounds.size.width.into(),
                bounds.size.height.into(),
                doc_w,
                doc_h,
                camera,
            )
        },
        move |bounds, placement, window, _cx| {
            let Some((x, y, w, h)) = placement else {
                return;
            };
            let (page_x, page_y) =
                page_origin(bounds.origin.x.into(), bounds.origin.y.into(), x, y);
            let scale = window.scale_factor();
            let (page_x, page_y, w, h) = snapped_page_rect(page_x, page_y, w, h, scale);
            let page_bounds = Bounds {
                origin: point(px(page_x), px(page_y)),
                size: size(px(w), px(h)),
            };
            let checker_image = checker.as_ref().and_then(|checker| {
                let viewport_w: f32 = bounds.size.width.into();
                let viewport_h: f32 = bounds.size.height.into();
                checker.borrow_mut().image_for(viewport_w, viewport_h)
            });
            if let Some((image, replaced)) = &checker_image {
                if let Some(replaced) = replaced {
                    let _ = window.drop_image(Arc::clone(replaced));
                }
                let destination = if crop_presented { bounds } else { page_bounds };
                let _ = window.paint_image(
                    destination,
                    bounds,
                    Corners::default(),
                    Arc::clone(image),
                    0,
                    false,
                );
            }
            let mut reported_error = false;
            if let Some(gpu) = &gpu_present {
                gpu.paint(window, bounds);
                // The GPU frame carries no live stroke patch, so the preview
                // overlays paint on top of it. An eraser preview replaces the
                // base, so the checker masks the old GPU ink under it first.
                for (rect, image, replaces_base) in previews {
                    let Some((left, top, tile_w, tile_h)) =
                        tile_destination(page_x, page_y, w, h, doc_w, doc_h, rect, scale)
                    else {
                        continue;
                    };
                    let tile_bounds = Bounds {
                        origin: point(px(left), px(top)),
                        size: size(px(tile_w), px(tile_h)),
                    };
                    if replaces_base && let Some((checker, _)) = &checker_image {
                        let (clip, image_bounds) =
                            preview_paint_rects(tile_bounds, page_bounds, bounds, true);
                        if let Err(error) = window.paint_image(
                            clip,
                            image_bounds,
                            Corners::default(),
                            Arc::clone(checker),
                            0,
                            false,
                        ) {
                            eprintln!("photrez: preview mask paint failed: {error:#}");
                        }
                    }
                    let (clip, image_bounds) =
                        preview_paint_rects(tile_bounds, page_bounds, bounds, false);
                    if let Err(error) =
                        window.paint_image(clip, image_bounds, Corners::default(), image, 0, false)
                    {
                        eprintln!("photrez: preview overlay paint failed: {error:#}");
                    }
                }
            } else if let Some(image) = &crop_preview {
                if let Err(error) = window.paint_image(
                    bounds,
                    bounds,
                    Corners::default(),
                    Arc::clone(image),
                    0,
                    false,
                ) {
                    eprintln!("photrez: crop preview paint failed: {error:#}");
                }
            } else {
                for (rect, image) in &images {
                    let Some((left, top, tile_w, tile_h)) =
                        tile_destination(page_x, page_y, w, h, doc_w, doc_h, *rect, scale)
                    else {
                        continue;
                    };
                    let tile_bounds = Bounds {
                        origin: point(px(left), px(top)),
                        size: size(px(tile_w), px(tile_h)),
                    };
                    if let Err(error) = window.paint_image(
                        bounds,
                        tile_bounds,
                        Corners::default(),
                        Arc::clone(image),
                        0,
                        false,
                    ) && !reported_error
                    {
                        eprintln!("photrez: canvas image paint failed: {error:#}");
                        reported_error = true;
                    }
                }
            }
            let mut overlay_mask = window.content_mask();
            overlay_mask.bounds = bounds;
            window.with_content_mask(Some(overlay_mask), |window| {
                #[cfg(test)]
                overlay_mask_probe::record(window.content_mask().bounds);
                if !crop_presented {
                    painted_artboard_chrome(window, page_bounds);
                }
                if let Some(selection) = overlay.selection {
                    // Marching ants: black/white 4/4 dashes on the shared 500 ms clock.
                    let phase = paint_phase.get() * 8.0;
                    let ants = |window: &mut gpui_kit::Window, ring: &[(f32, f32)]| {
                        painted_ants(window, ring, 1.0, phase, bounds);
                    };
                    if selection.angle.abs() < 1e-6 {
                        let rect = (selection.x, selection.y, selection.w, selection.h);
                        if let Some(selection_bounds) =
                            doc_rect_to_window(page_x, page_y, w, h, doc_w, doc_h, rect)
                        {
                            if selection.ellipse {
                                let center = (
                                    f32::from(selection_bounds.origin.x)
                                        + f32::from(selection_bounds.size.width) / 2.0,
                                    f32::from(selection_bounds.origin.y)
                                        + f32::from(selection_bounds.size.height) / 2.0,
                                );
                                painted_ants_ellipse(
                                    window,
                                    center,
                                    f32::from(selection_bounds.size.width) / 2.0,
                                    f32::from(selection_bounds.size.height) / 2.0,
                                    1.0,
                                    phase,
                                    bounds,
                                );
                            } else {
                                let left = f32::from(selection_bounds.origin.x);
                                let top = f32::from(selection_bounds.origin.y);
                                let right = left + f32::from(selection_bounds.size.width);
                                let bottom = top + f32::from(selection_bounds.size.height);
                                let ring = [
                                    (left, top),
                                    (right, top),
                                    (right, bottom),
                                    (left, bottom),
                                    (left, top),
                                ];
                                ants(window, &ring);
                            }
                        }
                    } else if selection.ellipse {
                        // A rotated ellipse keeps its shape, not its bounding box.
                        let center = (
                            selection.x + selection.w / 2.0,
                            selection.y + selection.h / 2.0,
                        );
                        let steps = 96usize;
                        let mut ring: Vec<(f32, f32)> = Vec::with_capacity(steps + 1);
                        for step in 0..=steps {
                            let t = step as f64 / steps as f64 * std::f64::consts::TAU;
                            let (sin, cos) = t.sin_cos();
                            let local = crate::app::transform_geometry::Point {
                                x: center.0 + selection.w / 2.0 * cos,
                                y: center.1 + selection.h / 2.0 * sin,
                            };
                            let turned = crate::app::transform_geometry::rotate_point(
                                local,
                                crate::app::transform_geometry::Point {
                                    x: center.0,
                                    y: center.1,
                                },
                                selection.angle,
                            );
                            if let Some(mapped) = doc_point_to_window(
                                page_x,
                                page_y,
                                w,
                                h,
                                doc_w,
                                doc_h,
                                [turned.x, turned.y],
                            ) {
                                ring.push((f32::from(mapped.x), f32::from(mapped.y)));
                            }
                        }
                        if ring.len() > 2 {
                            ants(window, &ring);
                        }
                    } else {
                        let corners = crate::app::transform_geometry::rotated_rect_corners(
                            selection.x,
                            selection.y,
                            selection.w,
                            selection.h,
                            selection.angle,
                        );
                        let mut screen: Vec<(f32, f32)> = corners
                            .iter()
                            .filter_map(|corner| {
                                doc_point_to_window(
                                    page_x,
                                    page_y,
                                    w,
                                    h,
                                    doc_w,
                                    doc_h,
                                    [corner.x, corner.y],
                                )
                                .map(|p| (f32::from(p.x), f32::from(p.y)))
                            })
                            .collect();
                        if screen.len() == 4 {
                            if let Some(&first_corner) = screen.first() {
                                screen.push(first_corner);
                            }
                            ants(window, &screen);
                        }
                    }
                    if selection.edit_mode {
                        let (top_mid, normal) = crate::app::transform_geometry::selection_pin(
                            selection.x,
                            selection.y,
                            selection.w,
                            selection.h,
                            selection.angle,
                        );
                        let mapped_top = doc_point_to_window(
                            page_x,
                            page_y,
                            w,
                            h,
                            doc_w,
                            doc_h,
                            [top_mid.x, top_mid.y],
                        );
                        if let Some(top) = mapped_top {
                            let unit = (normal.x as f32, normal.y as f32);
                            let anchor = (
                                f32::from(top.x) + unit.0 * 4.0,
                                f32::from(top.y) + unit.1 * 4.0,
                            );
                            let pin = (
                                f32::from(top.x) + unit.0 * 24.0,
                                f32::from(top.y) + unit.1 * 24.0,
                            );
                            let rim = (pin.0 - unit.0 * 5.0, pin.1 - unit.1 * 5.0);
                            painted_dashed_line(
                                window,
                                anchor,
                                rim,
                                1.0,
                                2.0,
                                2.0,
                                bounds,
                                color::ACCENT,
                            );
                            painted_circle(window, pin, 5.0, None, hsla(0., 0., 1., 1.));
                            painted_circle(window, pin, 5.0, Some(1.5), color::ACCENT);
                        }
                        // Selection edit mode: 8 px corner and 6 px edge squares.
                        let corners = crate::app::transform_geometry::rotated_rect_corners(
                            selection.x,
                            selection.y,
                            selection.w,
                            selection.h,
                            selection.angle,
                        );
                        let mapped: Vec<(f32, f32)> = corners
                            .iter()
                            .filter_map(|corner| {
                                doc_point_to_window(
                                    page_x,
                                    page_y,
                                    w,
                                    h,
                                    doc_w,
                                    doc_h,
                                    [corner.x, corner.y],
                                )
                                .map(|p| (f32::from(p.x), f32::from(p.y)))
                            })
                            .collect();
                        if mapped.len() == 4 {
                            for index in 0..4 {
                                painted_handle(window, mapped[index], 8.0);
                                let next = mapped[(index + 1) % 4];
                                painted_handle(
                                    window,
                                    (
                                        (mapped[index].0 + next.0) / 2.0,
                                        (mapped[index].1 + next.1) / 2.0,
                                    ),
                                    6.0,
                                );
                            }
                        }
                    }
                }
                if let Some(sprite) = overlay.rotate_cursor {
                    painted_rotate_cursor(
                        window,
                        (sprite.position[0], sprite.position[1]),
                        sprite.angle,
                    );
                }
                if overlay.crop_create_preview.is_some() {
                    let mut guide_mask = window.content_mask();
                    guide_mask.bounds = bounds;
                    window.with_content_mask(Some(guide_mask), |window| {
                        let guide_color = hsla(color::BRAND.h, color::BRAND.s, color::BRAND.l, 0.9);
                        for (vertical, position) in &overlay.guides {
                            let points = if *vertical {
                                [
                                    doc_point_to_window(
                                        page_x,
                                        page_y,
                                        w,
                                        h,
                                        doc_w,
                                        doc_h,
                                        [*position, -10_000.0],
                                    ),
                                    doc_point_to_window(
                                        page_x,
                                        page_y,
                                        w,
                                        h,
                                        doc_w,
                                        doc_h,
                                        [*position, 10_000.0],
                                    ),
                                ]
                            } else {
                                [
                                    doc_point_to_window(
                                        page_x,
                                        page_y,
                                        w,
                                        h,
                                        doc_w,
                                        doc_h,
                                        [-10_000.0, *position],
                                    ),
                                    doc_point_to_window(
                                        page_x,
                                        page_y,
                                        w,
                                        h,
                                        doc_w,
                                        doc_h,
                                        [10_000.0, *position],
                                    ),
                                ]
                            };
                            let [Some(from), Some(to)] = points else {
                                continue;
                            };
                            painted_dashed_line(
                                window,
                                (f32::from(from.x), f32::from(from.y)),
                                (f32::from(to.x), f32::from(to.y)),
                                1.5,
                                4.0,
                                2.0,
                                bounds,
                                guide_color,
                            );
                        }
                    });
                } else {
                    for (vertical, position) in &overlay.guides {
                        let guide_color = hsla(0.09, 0.9, 0.55, 0.9);
                        if *vertical {
                            if let Some(origin) = doc_point_to_window(
                                page_x,
                                page_y,
                                w,
                                h,
                                doc_w,
                                doc_h,
                                [*position, 0.0],
                            ) {
                                window.paint_quad(fill(
                                    Bounds {
                                        origin,
                                        size: size(px(1.), px(h)),
                                    },
                                    guide_color,
                                ));
                            }
                        } else if let Some(origin) = doc_point_to_window(
                            page_x,
                            page_y,
                            w,
                            h,
                            doc_w,
                            doc_h,
                            [0.0, *position],
                        ) {
                            window.paint_quad(fill(
                                Bounds {
                                    origin,
                                    size: size(px(w), px(1.)),
                                },
                                guide_color,
                            ));
                        }
                    }
                }
                if let Some(corners) = overlay.hover_highlight {
                    let points: Vec<Option<Point<Pixels>>> = corners
                        .iter()
                        .map(|corner| {
                            doc_point_to_window(page_x, page_y, w, h, doc_w, doc_h, *corner)
                        })
                        .collect();
                    if points.iter().all(Option::is_some) {
                        let mut path = PathBuilder::stroke(px(1.0));
                        for (index, point) in points.into_iter().flatten().enumerate() {
                            if index == 0 {
                                path.move_to(point);
                            } else {
                                path.line_to(point);
                            }
                        }
                        path.close();
                        if let Ok(path) = path.build() {
                            window.paint_path(path, color::ACCENT.opacity(0.8));
                        }
                    }
                }
                if let Some(cursor) = overlay.brush_cursor
                    && doc_w > 0.
                    && doc_h > 0.
                    && let Some(center) =
                        doc_point_to_window(page_x, page_y, w, h, doc_w, doc_h, cursor.center)
                {
                    let cx: f32 = center.x.into();
                    let cy: f32 = center.y.into();
                    let rx = (cursor.radii[0] * (w / doc_w) as f64) as f32;
                    let ry = (cursor.radii[1] * (h / doc_h) as f64) as f32;
                    let (sin, cos) = cursor.rotation.sin_cos();
                    let (sin, cos) = (sin as f32, cos as f32);
                    let ring = |width: f32| {
                        let mut path = PathBuilder::stroke(px(width));
                        for step in 0..=48 {
                            let t = step as f32 / 48.0 * std::f32::consts::TAU;
                            let (st, ct) = t.sin_cos();
                            let local_x = rx * ct;
                            let local_y = ry * st;
                            let x = cx + local_x * cos - local_y * sin;
                            let y = cy + local_x * sin + local_y * cos;
                            if step == 0 {
                                path.move_to(point(px(x), px(y)));
                            } else {
                                path.line_to(point(px(x), px(y)));
                            }
                        }
                        path.close();
                        path.build().ok()
                    };
                    if let Some(path) = ring(1.5) {
                        window.paint_path(path, hsla(0., 0., 0., 0.5));
                    }
                    if let Some(path) = ring(1.0) {
                        window.paint_path(path, hsla(0., 0., 1., 1.));
                    }
                    if cursor.crosshair {
                        let mut cross = PathBuilder::stroke(px(1.0));
                        cross.move_to(point(px(cx - 4.0), px(cy)));
                        cross.line_to(point(px(cx + 4.0), px(cy)));
                        cross.move_to(point(px(cx), px(cy - 4.0)));
                        cross.line_to(point(px(cx), px(cy + 4.0)));
                        if let Ok(path) = cross.build() {
                            window.paint_path(path, hsla(0., 0., 1., 1.));
                        }
                    }
                }
                if let Some(cursor) = overlay.tool_cursor {
                    tool_cursor_paint::painted_tool_cursor(
                        window,
                        (cursor.position[0], cursor.position[1]),
                        cursor.index,
                    );
                }
                if let Some(line) = overlay.gradient_line
                    && let (Some(start), Some(end)) = (
                        doc_point_to_window(page_x, page_y, w, h, doc_w, doc_h, line.start),
                        doc_point_to_window(page_x, page_y, w, h, doc_w, doc_h, line.end),
                    )
                {
                    let s = (f32::from(start.x), f32::from(start.y));
                    let e = (f32::from(end.x), f32::from(end.y));
                    let white = hsla(0., 0., 1., 1.);
                    if line.radial && doc_w > 0. {
                        let dx = line.end[0] - line.start[0];
                        let dy = line.end[1] - line.start[1];
                        let radius = ((dx * dx + dy * dy).sqrt() * (w / doc_w) as f64) as f32;
                        painted_circle(window, s, radius, Some(3.0), hsla(0., 0., 0., 0.4));
                        painted_dashed_circle(
                            window,
                            s,
                            radius,
                            1.5,
                            4.0,
                            4.0,
                            bounds,
                            color::ACCENT.opacity(0.9),
                        );
                    }
                    painted_dashed_line(
                        window,
                        s,
                        e,
                        3.0,
                        1.0e6,
                        0.0,
                        bounds,
                        hsla(0., 0., 0., 0.5),
                    );
                    painted_dashed_line(window, s, e, 2.0, 6.0, 3.0, bounds, color::ACCENT);
                    painted_circle(window, s, 6.0, None, color::ACCENT);
                    painted_circle(window, s, 6.0, Some(2.0), white);
                    painted_circle(window, e, 5.0, None, white);
                    painted_circle(window, e, 5.0, Some(2.5), color::ACCENT);
                }
                if let Some(preview) = &overlay.shape_preview
                    && let Some(destination) =
                        doc_rect_to_window(page_x, page_y, w, h, doc_w, doc_h, preview.rect)
                {
                    let _ = window.paint_image(
                        destination,
                        destination,
                        Corners::default(),
                        preview.image.clone(),
                        0,
                        false,
                    );
                }
                if let Some(text_box) = overlay.text_box_preview
                    && let Some(rect) =
                        doc_rect_to_window(page_x, page_y, w, h, doc_w, doc_h, text_box)
                {
                    window.paint_quad(outline(rect, color::ACCENT, BorderStyle::Dashed));
                }
                if let Some(marquee) = overlay.move_marquee
                    && let Some(rect) =
                        doc_rect_to_window(page_x, page_y, w, h, doc_w, doc_h, marquee)
                {
                    window.paint_quad(fill(rect, color::ACCENT.opacity(0.15)));
                    window.paint_quad(outline(rect, color::ACCENT, BorderStyle::Dashed));
                }
                if let Some(frame) = overlay.transform {
                    let mut path = PathBuilder::stroke(px(if overlay.transform_controls {
                        1.5
                    } else {
                        1.25
                    }));
                    if let Some(first) =
                        doc_point_to_window(page_x, page_y, w, h, doc_w, doc_h, frame.corners[0])
                    {
                        path.move_to(first);
                        let mut closed = true;
                        for corner in frame.corners.iter().skip(1) {
                            let Some(point) =
                                doc_point_to_window(page_x, page_y, w, h, doc_w, doc_h, *corner)
                            else {
                                closed = false;
                                break;
                            };
                            path.line_to(point);
                        }
                        if closed {
                            path.close();
                            if let Ok(path) = path.build() {
                                window.paint_path(path, color::ACCENT);
                            }
                        }
                    }
                    if !overlay.transform_controls {
                        let doc_per_screen = f64::from(doc_w) / f64::from(w).max(1.0);
                        let leg = (8.0 * doc_per_screen).max(1.0);
                        let mut brackets = PathBuilder::stroke(px(1.25));
                        let mut drew = false;
                        for index in 0..4 {
                            let corner = frame.corners[index];
                            let next = frame.corners[(index + 1) % 4];
                            let previous = frame.corners[(index + 3) % 4];
                            let leg_point = |towards: [f64; 2]| step_towards(corner, towards, leg);
                            if let (Some(origin), Some(a), Some(b)) = (
                                doc_point_to_window(page_x, page_y, w, h, doc_w, doc_h, corner),
                                doc_point_to_window(
                                    page_x,
                                    page_y,
                                    w,
                                    h,
                                    doc_w,
                                    doc_h,
                                    leg_point(next),
                                ),
                                doc_point_to_window(
                                    page_x,
                                    page_y,
                                    w,
                                    h,
                                    doc_w,
                                    doc_h,
                                    leg_point(previous),
                                ),
                            ) {
                                brackets.move_to(origin);
                                brackets.line_to(a);
                                brackets.move_to(origin);
                                brackets.line_to(b);
                                drew = true;
                            }
                        }
                        if drew && let Ok(path) = brackets.build() {
                            window.paint_path(path, color::ACCENT);
                        }
                    }
                    let handle_edge = 8.0f32;
                    let visible_handles: &[[f64; 2]] = if overlay.transform_controls {
                        &frame.handles
                    } else {
                        &[]
                    };
                    // The transform overlay draws a rotate pin 20 px above the top edge.
                    if overlay.transform_controls && frame.show_pin {
                        let window_corners: Vec<(f32, f32)> = frame
                            .corners
                            .iter()
                            .filter_map(|corner| {
                                doc_point_to_window(page_x, page_y, w, h, doc_w, doc_h, *corner)
                                    .map(|p| (f32::from(p.x), f32::from(p.y)))
                            })
                            .collect();
                        if window_corners.len() == 4 {
                            let top_mid = (
                                (window_corners[0].0 + window_corners[1].0) / 2.0,
                                (window_corners[0].1 + window_corners[1].1) / 2.0,
                            );
                            let center = (
                                window_corners.iter().map(|p| p.0).sum::<f32>() / 4.0,
                                window_corners.iter().map(|p| p.1).sum::<f32>() / 4.0,
                            );
                            let edge = (
                                window_corners[1].0 - window_corners[0].0,
                                window_corners[1].1 - window_corners[0].1,
                            );
                            let mut normal = (-edge.1, edge.0);
                            let length = (normal.0 * normal.0 + normal.1 * normal.1).sqrt();
                            if length > f32::EPSILON {
                                normal = (normal.0 / length, normal.1 / length);
                                if normal.0 * (top_mid.0 - center.0)
                                    + normal.1 * (top_mid.1 - center.1)
                                    < 0.0
                                {
                                    normal = (-normal.0, -normal.1);
                                }
                                let pin =
                                    (top_mid.0 + normal.0 * 20.0, top_mid.1 + normal.1 * 20.0);
                                let mut stem = PathBuilder::stroke(px(1.25));
                                stem.move_to(point(px(top_mid.0), px(top_mid.1)));
                                stem.line_to(point(px(pin.0), px(pin.1)));
                                if let Ok(path) = stem.build() {
                                    window.paint_path(path, color::ACCENT);
                                }
                                painted_circle(window, pin, 4.5, None, hsla(0., 0., 1., 1.));
                                painted_circle(window, pin, 4.5, Some(1.5), color::ACCENT);
                            }
                        }
                    }
                    for (index, handle) in visible_handles.iter().enumerate() {
                        if !frame.handles_visible.get(index).copied().unwrap_or(true) {
                            continue;
                        }
                        let Some(center) =
                            doc_point_to_window(page_x, page_y, w, h, doc_w, doc_h, *handle)
                        else {
                            continue;
                        };
                        painted_handle(
                            window,
                            (f32::from(center.x), f32::from(center.y)),
                            handle_edge,
                        );
                    }
                }
                if let Some(crop) = overlay.crop
                    && let Some(rect) = doc_rect_to_window(page_x, page_y, w, h, doc_w, doc_h, crop)
                {
                    let mask = if overlay.crop_delete_pixels {
                        gpui_kit::rgb(0x161618).alpha(0.98)
                    } else {
                        gpui_kit::rgb(0x000000).alpha(0.5)
                    };
                    let rotation = overlay.crop_rotation;
                    let corners_doc = crate::app::transform_geometry::rotated_rect_corners(
                        crop.0, crop.1, crop.2, crop.3, rotation,
                    );
                    let corners_screen: Vec<_> = corners_doc
                        .iter()
                        .filter_map(|corner| {
                            doc_point_to_window(
                                page_x,
                                page_y,
                                w,
                                h,
                                doc_w,
                                doc_h,
                                [corner.x, corner.y],
                            )
                        })
                        .collect();
                    if corners_screen.len() == 4 {
                        let viewport = [
                            bounds.origin,
                            point(bounds.origin.x + bounds.size.width, bounds.origin.y),
                            bounds.bottom_right(),
                            point(bounds.origin.x, bounds.origin.y + bounds.size.height),
                        ];
                        let hole = [
                            corners_screen[0],
                            corners_screen[3],
                            corners_screen[2],
                            corners_screen[1],
                        ];
                        let mut shield = PathBuilder::fill();
                        shield.add_polygon(&viewport, true);
                        shield.add_polygon(&hole, true);
                        if let Ok(path) = shield.build() {
                            let mut shield_mask = window.content_mask();
                            shield_mask.bounds = bounds;
                            window.with_content_mask(Some(shield_mask), |window| {
                                window.paint_layer(bounds, |window| window.paint_path(path, mask));
                            });
                        }
                    }
                    if rotation == 0.0 {
                        window.paint_quad(outline(
                            rect,
                            hsla(0., 0., 0., 0.55),
                            BorderStyle::Solid,
                        ));
                        let inner = Bounds {
                            origin: point(rect.origin.x + px(1.), rect.origin.y + px(1.)),
                            size: size(rect.size.width - px(2.), rect.size.height - px(2.)),
                        };
                        window.paint_quad(outline(
                            inner,
                            hsla(0., 0., 1., 0.9),
                            BorderStyle::Solid,
                        ));
                    } else if corners_screen.len() == 4 {
                        for (width, color) in
                            [(2.0, hsla(0., 0., 0., 0.55)), (1.0, hsla(0., 0., 1., 0.9))]
                        {
                            let mut frame = PathBuilder::stroke(px(width));
                            frame.add_polygon(&corners_screen, true);
                            if let Ok(path) = frame.build() {
                                window.paint_path(path, color);
                            }
                        }
                    }
                    let screen_center = point(
                        rect.origin.x + rect.size.width / 2.0,
                        rect.origin.y + rect.size.height / 2.0,
                    );
                    let rotate_screen = |position: Point<Pixels>| {
                        if rotation == 0.0 {
                            return position;
                        }
                        let rotated = crate::app::transform_geometry::rotate_point(
                            crate::app::transform_geometry::Point {
                                x: f64::from(position.x),
                                y: f64::from(position.y),
                            },
                            crate::app::transform_geometry::Point {
                                x: f64::from(screen_center.x),
                                y: f64::from(screen_center.y),
                            },
                            rotation,
                        );
                        point(px(rotated.x as f32), px(rotated.y as f32))
                    };
                    let segments = crate::crop_geometry::crop_guide_segments(
                        f64::from(f32::from(rect.size.width)),
                        f64::from(f32::from(rect.size.height)),
                        overlay.crop_guides,
                    );
                    if !segments.is_empty() {
                        let mut path = PathBuilder::stroke(px(1.0));
                        for (start, end) in segments {
                            path.move_to(rotate_screen(point(
                                rect.origin.x + px(start[0] as f32),
                                rect.origin.y + px(start[1] as f32),
                            )));
                            path.line_to(rotate_screen(point(
                                rect.origin.x + px(end[0] as f32),
                                rect.origin.y + px(end[1] as f32),
                            )));
                        }
                        if let Ok(path) = path.build() {
                            window.paint_path(path, color::WHITE_30);
                        }
                    }
                    let handle_edge = 8.0f32;
                    let center_x = rect.origin.x + rect.size.width / 2.;
                    let center_y = rect.origin.y + rect.size.height / 2.;
                    let xs = [rect.origin.x, center_x, rect.origin.x + rect.size.width];
                    let ys = [rect.origin.y, center_y, rect.origin.y + rect.size.height];
                    for (column, x) in xs.iter().enumerate() {
                        for (row, y) in ys.iter().enumerate() {
                            if column == 1 && row == 1 {
                                continue;
                            }
                            let center = point(*x, *y);
                            if rotation == 0.0 {
                                let bounds = Bounds {
                                    origin: point(
                                        center.x - px(handle_edge / 2.),
                                        center.y - px(handle_edge / 2.),
                                    ),
                                    size: size(px(handle_edge), px(handle_edge)),
                                };
                                window.paint_quad(fill(bounds, hsla(0., 0., 1., 0.9)));
                                window.paint_quad(outline(
                                    bounds,
                                    hsla(0., 0., 0., 0.35),
                                    BorderStyle::Solid,
                                ));
                            } else {
                                let half = px(handle_edge / 2.);
                                let square = [
                                    point(center.x - half, center.y - half),
                                    point(center.x + half, center.y - half),
                                    point(center.x + half, center.y + half),
                                    point(center.x - half, center.y + half),
                                ]
                                .map(rotate_screen);
                                let mut fill_path = PathBuilder::fill();
                                fill_path.add_polygon(&square, true);
                                if let Ok(path) = fill_path.build() {
                                    window.paint_path(path, hsla(0., 0., 1., 0.9));
                                }
                                let mut stroke = PathBuilder::stroke(px(1.0));
                                stroke.add_polygon(&square, true);
                                if let Ok(path) = stroke.build() {
                                    window.paint_path(path, hsla(0., 0., 0., 0.35));
                                }
                            }
                        }
                    }
                }
                if let Some((x, y, width, height)) = overlay.crop_create_preview {
                    let [left, top, right, bottom] =
                        [x, y, x + width, y + height].map(|coordinate| coordinate as f32);
                    if [left, top, right, bottom]
                        .iter()
                        .all(|coordinate| coordinate.is_finite())
                    {
                        let mut preview_mask = window.content_mask();
                        preview_mask.bounds = bounds;
                        window.with_content_mask(Some(preview_mask), |window| {
                            for (from, to) in [
                                ((left, top), (right, top)),
                                ((right, top), (right, bottom)),
                                ((right, bottom), (left, bottom)),
                                ((left, bottom), (left, top)),
                            ] {
                                painted_dashed_line(
                                    window,
                                    from,
                                    to,
                                    1.5,
                                    4.0,
                                    2.0,
                                    bounds,
                                    color::ACCENT,
                                );
                            }
                        });
                    }
                }
            });
        },
    )
    .flex_1()
    .min_h(px(0.0))
    .w_full()
    .bg(color::CANVAS);
    animated_canvas(element, ants_phase, animate_ants)
}

/// Test-only observation of the mask the canvas overlays paint under.
#[cfg(test)]
pub(crate) mod overlay_mask_probe {
    use std::cell::Cell;

    use gpui_kit::{Bounds, Pixels};

    thread_local! {
        #[allow(
            clippy::missing_const_for_thread_local,
            reason = "the initializer already uses a const block"
        )]
        static LAST_MASK: Cell<Option<Bounds<Pixels>>> = const { Cell::new(None) };
    }

    pub(crate) fn record(bounds: Bounds<Pixels>) {
        LAST_MASK.with(|last| last.set(Some(bounds)));
    }

    pub(crate) fn take() -> Option<Bounds<Pixels>> {
        LAST_MASK.with(Cell::take)
    }
}

#[cfg(test)]
mod tests;
