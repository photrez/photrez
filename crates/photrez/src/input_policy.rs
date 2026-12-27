//! # input_policy - pointer and brush chain
//!
//! Owns: pointer/brush input policy - turning window events into tool actions
//! and `photrez-core` commands.
//!
//! Must not own: painting (`display/`), widget layout (`views/`), or document
//! mutation outside core commands.

pub mod brush;

use std::rc::Rc;

use photrez_core::raster::brush::engine::BrushStrokeEngine;
use photrez_core::raster::brush::tip::BrushTip;
#[cfg(test)]
use photrez_core::raster::brush::tip::bilinear_resize_premul;
use photrez_core::raster::paint::raster::RasterDab;
#[cfg(test)]
use photrez_core::raster::paint::raster::{RasterTip, rasterize_dabs};

use crate::state::ToolId;

/// The primary shortcut modifier: Command on macOS (plus Control), Control elsewhere.
pub(crate) fn secondary(modifiers: &gpui_kit::Modifiers, is_mac: bool) -> bool {
    if is_mac {
        modifiers.platform || modifiers.control
    } else {
        modifiers.control
    }
}

/// True when a keystroke carries a command or Alt modifier, so it is a chord.
pub(crate) fn shortcut_chord(modifiers: &gpui_kit::Modifiers, is_mac: bool) -> bool {
    secondary(modifiers, is_mac) || modifiers.alt || modifiers.platform
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CursorPolicy {
    SystemDefault,
    Crosshair,
    /// The rotate hover. The platform cursor stays the default because the
    /// native cursor or the painted sprite supplies the rotate icon.
    Rotate,
    Text,
    Grabbing,
    /// The clone affordance: the cursor switches to copy while the
    /// pointer holds Alt during a Move drag.
    Cloning,
    OpenHand,
    ResizeNwse,
    ResizeNesw,
    ResizeEw,
    ResizeNs,
    NotAllowed,
}

/// The tool-level cursor inputs. Handle and rotate cursors are not decided here:
/// `App::canvas_cursor_policy` hit-tests the crop and transform handles and
/// replaces this value with the matching resize or crosshair variant.
#[derive(Clone, Copy, Debug)]
pub(crate) struct CursorContext {
    pub tool: ToolId,
    pub phase: GesturePhase,
    pub layer_locked: bool,
    pub layer_paintable: bool,
    pub layer_hidden: bool,
    pub eraser_transparency_blocked: bool,
    /// A Move transform is in flight on the canvas.
    pub dragging: bool,
    /// Alt as the pointer last reported it.
    pub cloning: bool,
}

pub(crate) fn cursor_policy_for_tool(tool: ToolId) -> CursorPolicy {
    match tool {
        // Move can vary its cursor by handle; this hitbox has no
        // handle-specific regions.
        ToolId::Move | ToolId::Brush | ToolId::Eraser => CursorPolicy::SystemDefault,
        ToolId::Selection
        | ToolId::Crop
        | ToolId::Eyedropper
        | ToolId::PaintBucket
        | ToolId::Gradient
        | ToolId::Shape => CursorPolicy::Crosshair,
        ToolId::Text => CursorPolicy::Text,
    }
}

pub(crate) fn cursor_policy_for_context(context: CursorContext) -> CursorPolicy {
    let writes = matches!(
        context.tool,
        ToolId::Brush | ToolId::Eraser | ToolId::PaintBucket | ToolId::Gradient
    );
    if writes && (!context.layer_paintable || context.layer_locked || context.layer_hidden) {
        return CursorPolicy::NotAllowed;
    }
    if context.tool == ToolId::Eraser && context.eraser_transparency_blocked {
        return CursorPolicy::NotAllowed;
    }
    if context.tool == ToolId::Move && (context.phase == GesturePhase::Action || context.dragging) {
        return if context.cloning {
            CursorPolicy::Cloning
        } else {
            CursorPolicy::Grabbing
        };
    }
    cursor_policy_for_tool(context.tool)
}

/// A non-brush pointer gesture that is waiting for pointer-up.
pub struct PendingGesture {
    pub tool: ToolId,
    pub start: (f64, f64),
    pub last: (f64, f64),
    pub start_screen: (f64, f64),
    pub last_screen: (f64, f64),
    pub crop_start: Option<crate::crop_geometry::CropSnapshot>,
    pub crop_pasteboard: bool,
    pub crop_replacement_started: bool,
    pub crop_modern_create: bool,
    pub crop_modern_drag_started: bool,
    pub crop_modern_preview: Option<[f64; 4]>,
    pub(crate) crop_snap_targets: Option<crate::crop_geometry::CropSnapTargets>,
    /// Shift constrains a pixel selection to a square.
    pub shift: bool,
    /// Alt grows a pixel selection from its centre instead of its corner.
    pub alt: bool,
}

/// The explicit gesture lifecycle from the input contract.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GesturePhase {
    #[default]
    Idle,
    Action,
    Committed,
    Cleanup,
}

impl GesturePhase {
    fn can_advance_to(self, next: Self) -> bool {
        matches!(
            (self, next),
            (Self::Idle, Self::Action)
                | (Self::Action, Self::Committed)
                | (Self::Committed, Self::Cleanup)
                | (Self::Cleanup, Self::Idle)
        )
    }
}

/// The core layer a gesture mutates, captured at pointer-down.
pub struct PaintTarget {
    pub doc_id: String,
    pub layer_id: String,
    pub width: u32,
    pub height: u32,
    pub base_pixels: Vec<u8>,
}

/// The layer a brush/eraser stroke targets. It carries no full-layer pixel
/// copy; the preview reads the canonical crop and the commit reads the store.
pub struct BrushTarget {
    pub doc_id: String,
    pub layer_id: String,
    pub width: u32,
    pub height: u32,
    /// The layer placement that maps document points into the stroke buffer.
    pub transform: photrez_core::document::content::Transform2D,
    /// The Background layer erases to the background swatch, not to
    /// transparent pixels.
    pub is_background: bool,
}

/// One in-flight brush or eraser stroke.
pub struct BrushStroke {
    pub target: BrushTarget,
    pub engine: BrushStrokeEngine,
    pub dabs: Vec<RasterDab>,
    /// Sparse premultiplied tiles for the dabs stamped so far.
    pub buffer: photrez_core::raster::brush::stroke_buffer::ActiveStrokeBuffer,
    /// Number of dabs already stamped into `buffer`.
    pub rasterized: usize,
    pub tip: Rc<BrushTip>,
    pub eraser: bool,
    /// `opacity * flow` from the tool settings; every dab carries it.
    pub dab_alpha: f64,
    pub last: (f64, f64),
}

/// One-entry tip cache keyed by the settings that shape the mask.
///
/// The paint overlay pre-warms this off the pointer path; building an 800 px
/// mask and its diagnostic upscales on every stroke cost ~40 ms of
/// first-pixel latency. A changed size/hardness/colour rebuilds once.
#[derive(Default)]
pub(crate) struct BrushTipCache {
    entry: Option<(u64, u64, [u8; 4], Rc<BrushTip>)>,
}

impl BrushTipCache {
    pub(crate) fn get(&mut self, size: f64, hardness: f64, color: [u8; 4]) -> Rc<BrushTip> {
        let key = (size.to_bits(), hardness.to_bits(), color);
        if let Some((size_bits, hardness_bits, cached_color, tip)) = &self.entry
            && (*size_bits, *hardness_bits, *cached_color) == key
        {
            return Rc::clone(tip);
        }
        let tip = Rc::new(brush::build_tip(size, hardness, color));
        self.entry = Some((key.0, key.1, key.2, Rc::clone(&tip)));
        tip
    }
}

#[derive(Default)]
pub struct InputState {
    phase: GesturePhase,
    brush: Option<BrushStroke>,
}

impl InputState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn phase(&self) -> GesturePhase {
        self.phase
    }

    pub fn has_active_brush(&self) -> bool {
        self.brush.is_some()
    }

    /// Begin a brush/eraser stroke. Refuses unless the machine is idle.
    pub fn begin_brush(&mut self, stroke: BrushStroke) -> bool {
        if self.brush.is_some() || !self.advance(GesturePhase::Action) {
            return false;
        }
        self.brush = Some(stroke);
        true
    }

    /// Feed one document-space pointer move. Returns the number of new dabs.
    pub fn update_brush(&mut self, x: f64, y: f64) -> usize {
        if self.phase != GesturePhase::Action {
            return 0;
        }
        let Some(stroke) = self.brush.as_mut() else {
            return 0;
        };
        stroke.engine.update(x, y);
        let produced = stroke.engine.dabs().to_vec();
        let alpha = stroke.dab_alpha;
        for pair in produced.as_chunks::<2>().0.iter() {
            stroke.dabs.push(RasterDab {
                x: pair[0],
                y: pair[1],
                alpha,
            });
        }
        stroke.last = (x, y);
        produced.len() / 2
    }

    /// Emit a terminal dab at release when spacing suppressed the final point.
    pub fn force_terminal_dab(&mut self, x: f64, y: f64) -> usize {
        if self.phase != GesturePhase::Action {
            return 0;
        }
        let Some(stroke) = self.brush.as_mut() else {
            return 0;
        };
        if let Some(last) = stroke.dabs.last() {
            let doc_dx = (last.x - x) * stroke.target.transform.scale_x;
            let doc_dy = (last.y - y) * stroke.target.transform.scale_y;
            if doc_dx.hypot(doc_dy) < 1.0 {
                return 0;
            }
        }
        let alpha = stroke.dab_alpha;
        stroke.dabs.push(RasterDab { x, y, alpha });
        stroke.last = (x, y);
        1
    }

    /// Close the action phase and hand the stroke to the committer.
    pub fn finish_brush(&mut self) -> Option<BrushStroke> {
        if self.phase != GesturePhase::Action || !self.advance(GesturePhase::Committed) {
            return None;
        }
        self.brush.take()
    }

    /// `Committed -> Cleanup -> Idle`; refuses out-of-order cleanup.
    pub fn cleanup(&mut self) -> bool {
        if self.phase != GesturePhase::Committed {
            return false;
        }
        self.advance(GesturePhase::Cleanup) && self.advance(GesturePhase::Idle)
    }

    /// Drop any in-flight stroke without committing (pointer cancel / Escape).
    pub fn cancel(&mut self) {
        self.brush = None;
        self.phase = GesturePhase::Idle;
    }

    fn advance(&mut self, next: GesturePhase) -> bool {
        if !self.phase.can_advance_to(next) {
            return false;
        }
        self.phase = next;
        true
    }

    pub(crate) fn active_brush(&self) -> Option<&BrushStroke> {
        self.brush.as_ref()
    }

    pub(crate) fn active_brush_mut(&mut self) -> Option<&mut BrushStroke> {
        self.brush.as_mut()
    }
}

/// One display-scale preview patch. `doc_*` is the document-space destination;
/// `image_*` is the smaller preview raster; the display scales the image into
/// the destination.
#[derive(Clone, Debug)]
#[cfg(test)]
pub(crate) struct ScaledPreviewPatch {
    pub doc_x: u32,
    pub doc_y: u32,
    pub doc_width: u32,
    pub doc_height: u32,
    pub image_width: u32,
    pub image_height: u32,
    pub data: Vec<u8>,
}

/// Document-space rectangle a preview paints over.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
pub(crate) struct PreviewRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

/// Pixels a preview is rendered on top of: the whole composited document or a
/// crop read back from the display.
#[cfg(test)]
pub(crate) struct PreviewBase<'a> {
    pixels: &'a [u8],
    x: u32,
    y: u32,
    width: u32,
    height: u32,
    doc_width: u32,
    doc_height: u32,
}

#[cfg(test)]
impl<'a> PreviewBase<'a> {
    /// Document-sized base pixels, used by the generator tests.
    #[cfg(test)]
    pub(crate) fn document(pixels: &'a [u8], width: u32, height: u32) -> Self {
        Self {
            pixels,
            x: 0,
            y: 0,
            width,
            height,
            doc_width: width,
            doc_height: height,
        }
    }

    /// Crop-sized base pixels read from the display composite. Rendering the
    /// stroke over the composite is what makes a preview correct on documents
    /// with more than one layer.
    pub(crate) fn region(
        pixels: &'a [u8],
        rect: PreviewRect,
        doc_width: u32,
        doc_height: u32,
    ) -> Self {
        Self {
            pixels,
            x: rect.x,
            y: rect.y,
            width: rect.width,
            height: rect.height,
            doc_width,
            doc_height,
        }
    }
}

/// The document rectangle a stroke's dabs can touch, including the stamp
/// margin. `None` means the stroke has no dabs yet.
#[cfg(test)]
pub(crate) fn preview_rect(
    dabs: &[RasterDab],
    tip: &BrushTip,
    doc_width: u32,
    doc_height: u32,
) -> Result<Option<PreviewRect>, String> {
    if doc_width == 0 || doc_height == 0 {
        return Err("preview layer dimensions are zero".to_owned());
    }
    if dabs.is_empty() {
        return Ok(None);
    }
    let doc_w = i64::from(doc_width);
    let doc_h = i64::from(doc_height);
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for dab in dabs {
        if !dab.x.is_finite() || !dab.y.is_finite() || !dab.alpha.is_finite() {
            return Err("preview dab coordinates are not finite".to_owned());
        }
        min_x = min_x.min(dab.x);
        min_y = min_y.min(dab.y);
        max_x = max_x.max(dab.x);
        max_y = max_y.max(dab.y);
    }
    let tip_span = (tip.diameter as f64)
        .max(tip.width as f64)
        .max(tip.height as f64);
    let margin = (tip_span / 2.0).ceil() as i64 + 2;
    let x0 = ((min_x.floor() as i64) - margin).clamp(0, doc_w - 1);
    let y0 = ((min_y.floor() as i64) - margin).clamp(0, doc_h - 1);
    let x1 = ((max_x.ceil() as i64) + margin).clamp(x0 + 1, doc_w);
    let y1 = ((max_y.ceil() as i64) + margin).clamp(y0 + 1, doc_h);
    Ok(Some(PreviewRect {
        x: x0 as u32,
        y: y0 as u32,
        width: (x1 - x0) as u32,
        height: (y1 - y0) as u32,
    }))
}

/// Render the whole current stroke at display scale over the composite crop.
/// The preview stays display-sized (bounded by `max_edge`) while the
/// pointer-up commit remains the exact full-resolution authority.
///
/// The tip is resampled to the preview stamp size first, so the preview
/// rasterizer reads a stamp-sized bitmap instead of the full-resolution tip.
#[cfg(test)]
pub(crate) fn scaled_preview_patches(
    base: PreviewBase<'_>,
    dabs: &[RasterDab],
    tip: &BrushTip,
    eraser: bool,
    display_scale: f64,
    max_edge: u32,
) -> Result<Vec<ScaledPreviewPatch>, String> {
    if !display_scale.is_finite() || display_scale <= 0.0 {
        return Err("preview display scale is invalid".to_owned());
    }
    let expected = (base.width as usize)
        .checked_mul(base.height as usize)
        .and_then(|pixels| pixels.checked_mul(4))
        .ok_or_else(|| "preview base size overflow".to_owned())?;
    if base.pixels.len() != expected {
        return Err("preview base buffer length mismatch".to_owned());
    }
    let Some(rect) = preview_rect(dabs, tip, base.doc_width, base.doc_height)? else {
        return Ok(Vec::new());
    };
    if rect.x < base.x
        || rect.y < base.y
        || rect.x + rect.width > base.x + base.width
        || rect.y + rect.height > base.y + base.height
    {
        return Err("preview base does not cover the stroke crop".to_owned());
    }
    let x0 = i64::from(rect.x);
    let y0 = i64::from(rect.y);
    let crop_w = rect.width as usize;
    let crop_h = rect.height as usize;
    let source_width = base.width as usize;
    let source_height = base.height as usize;
    let local_x0 = i64::from(rect.x - base.x);
    let local_y0 = i64::from(rect.y - base.y);

    let base_scale = display_scale.clamp(0.0, 1.0);
    let cap = max_edge.max(1) as f64;
    let scale = base_scale
        .min(cap / crop_w as f64)
        .min(cap / crop_h as f64)
        .clamp(1e-4, 1.0);
    let preview_w = ((crop_w as f64 * scale).ceil() as usize).max(1);
    let preview_h = ((crop_h as f64 * scale).ceil() as usize).max(1);
    let preview_base = downsample_premultiplied(
        base.pixels,
        source_width,
        source_height,
        local_x0,
        local_y0,
        crop_w,
        crop_h,
        preview_w,
        preview_h,
    )?;
    let shifted: Vec<RasterDab> = dabs
        .iter()
        .map(|dab| RasterDab {
            x: (dab.x - x0 as f64) * scale,
            y: (dab.y - y0 as f64) * scale,
            alpha: dab.alpha,
        })
        .collect();
    let preview_brush = (tip.diameter as f64 * scale).max(1.0);
    let preview_tip_edge = (preview_brush.ceil() as u32)
        .min(tip.width.min(tip.height))
        .max(1);
    let preview_tip_data = resize_tip_premultiplied(tip, preview_tip_edge);
    let raster_tip = RasterTip {
        width: preview_tip_edge as usize,
        height: preview_tip_edge as usize,
        data: &preview_tip_data,
    };
    let (_, patches) = rasterize_dabs(
        preview_w,
        preview_h,
        preview_base,
        eraser,
        preview_brush,
        &shifted,
        &raster_tip,
    );

    let mut result = Vec::with_capacity(patches.len());
    for patch in patches {
        let doc_x = (x0 as f64 + patch.x as f64 / scale)
            .round()
            .clamp(0.0, base.doc_width as f64 - 1.0) as u32;
        let doc_y = (y0 as f64 + patch.y as f64 / scale)
            .round()
            .clamp(0.0, base.doc_height as f64 - 1.0) as u32;
        let doc_right = (x0 as f64 + (patch.x + patch.w as i64) as f64 / scale)
            .round()
            .clamp(doc_x as f64 + 1.0, base.doc_width as f64) as u32;
        let doc_bottom = (y0 as f64 + (patch.y + patch.h as i64) as f64 / scale)
            .round()
            .clamp(doc_y as f64 + 1.0, base.doc_height as f64) as u32;
        let image_width =
            u32::try_from(patch.w).map_err(|_| "preview image width overflow".to_owned())?;
        let image_height =
            u32::try_from(patch.h).map_err(|_| "preview image height overflow".to_owned())?;
        let expected = image_width as usize * image_height as usize * 4;
        if patch.data.len() != expected {
            return Err("preview patch buffer length mismatch".to_owned());
        }
        result.push(ScaledPreviewPatch {
            doc_x,
            doc_y,
            doc_width: doc_right - doc_x,
            doc_height: doc_bottom - doc_y,
            image_width,
            image_height,
            data: patch.data,
        });
    }
    Ok(result)
}

/// Downsample the colorized tip to the preview stamp resolution. The
/// resampler works on premultiplied pixels and emits straight RGBA, so the
/// result feeds `RasterTip` unchanged.
#[cfg(test)]
fn resize_tip_premultiplied(tip: &BrushTip, edge: u32) -> Vec<u8> {
    let mut premultiplied = tip.rgba_data_size.clone();
    for pixel in premultiplied.as_chunks_mut::<4>().0.iter_mut() {
        let alpha = pixel[3] as u32;
        for channel in pixel.iter_mut().take(3) {
            *channel = ((*channel as u32 * alpha + 127) / 255) as u8;
        }
    }
    bilinear_resize_premul(&premultiplied, tip.width, tip.height, edge, edge)
}

/// Below this output area one scope is cheaper than a thread split.
const DOWNSAMPLE_PARALLEL_MIN: usize = 65_536;
const DOWNSAMPLE_MAX_WORKERS: usize = 8;

/// One preview pixel source: contiguous rows (tests only), or the sparse
/// canonical grid.
pub(crate) enum DownsampleSource<'a> {
    #[cfg(test)]
    Rows(&'a [u8]),
    Tiles(&'a photrez_core::raster::state_node::TileGrid),
}

impl DownsampleSource<'_> {
    /// One LOD 0 source pixel as premultiplied colour with straight alpha.
    #[inline]
    fn pixel(&self, _source_width: usize, x: usize, y: usize) -> [u8; 4] {
        match self {
            #[cfg(test)]
            Self::Rows(bytes) => {
                let index = (y * _source_width + x) * 4;
                premultiply(bytes[index..index + 4].try_into().unwrap_or([0; 4]))
            }
            Self::Tiles(grid) => premultiply(grid.pixel_at(x as u32, y as u32)),
        }
    }

    /// One mip pixel, premultiplied for the box average. Row sources have no
    /// mip levels.
    #[inline]
    fn mip_pixel(&self, x: u32, y: u32, lod: u32) -> [u8; 4] {
        match self {
            #[cfg(test)]
            Self::Rows(_) => unreachable!("row sources have no mip levels"),
            Self::Tiles(grid) => premultiply(grid.pixel_at_lod(lod, x, y)),
        }
    }
}

/// Premultiply one straight-alpha pixel with the downsample's rounding.
#[inline]
fn premultiply(pixel: [u8; 4]) -> [u8; 4] {
    let alpha = pixel[3] as u32;
    match alpha {
        0 => [0; 4],
        255 => pixel,
        _ => {
            let half = alpha / 2;
            [
                ((pixel[0] as u32 * alpha + half) / 255) as u8,
                ((pixel[1] as u32 * alpha + half) / 255) as u8,
                ((pixel[2] as u32 * alpha + half) / 255) as u8,
                alpha as u8,
            ]
        }
    }
}

/// The coarsest mip level whose pixel still covers at least one output pixel
/// at this source-to-output scale.
pub(crate) fn preview_lod_for_scale(scale: f64) -> u32 {
    if !scale.is_finite() || scale <= 0.0 {
        return 0;
    }
    let ratio = 1.0 / scale;
    let mut lod = 0;
    while lod < 3 && (1u32 << (lod + 1)) as f64 <= ratio {
        lod += 1;
    }
    lod
}

fn preview_lod(out_w: usize, out_h: usize, crop_w: usize, crop_h: usize) -> u32 {
    if out_w == 0 || out_h == 0 || crop_w == 0 || crop_h == 0 {
        return 0;
    }
    let scale = (out_w as f64 / crop_w as f64).max(out_h as f64 / crop_h as f64);
    preview_lod_for_scale(scale)
}

#[allow(clippy::too_many_arguments)] // one geometric record plus the destination row
fn downsample_row(
    source: &DownsampleSource<'_>,
    source_width: usize,
    x0: usize,
    y0: usize,
    crop_w: usize,
    crop_h: usize,
    out_w: usize,
    out_h: usize,
    oy: usize,
    row: &mut [u8],
) {
    let sy0 = (oy * crop_h) / out_h;
    let sy1 = (((oy + 1) * crop_h) / out_h).max(sy0 + 1).min(crop_h);
    for ox in 0..out_w {
        let sx0 = (ox * crop_w) / out_w;
        let sx1 = (((ox + 1) * crop_w) / out_w).max(sx0 + 1).min(crop_w);
        let mut red = 0u64;
        let mut green = 0u64;
        let mut blue = 0u64;
        let mut alpha = 0u64;
        let mut count = 0u64;
        for sy in sy0..sy1 {
            for sx in sx0..sx1 {
                let pixel = source.pixel(source_width, x0 + sx, y0 + sy);
                red += pixel[0] as u64;
                green += pixel[1] as u64;
                blue += pixel[2] as u64;
                alpha += pixel[3] as u64;
                count += 1;
            }
        }
        let at = ox * 4;
        row[at] = red.checked_div(count).unwrap_or(0) as u8;
        row[at + 1] = green.checked_div(count).unwrap_or(0) as u8;
        row[at + 2] = blue.checked_div(count).unwrap_or(0) as u8;
        row[at + 3] = alpha.checked_div(count).unwrap_or(0) as u8;
    }
}

/// Average the mip pixels covering one output row, weighted by how much of
/// each mip pixel's LOD 0 footprint the box filter actually covers.
#[allow(clippy::too_many_arguments)] // one geometric record plus the destination row
fn downsample_row_mip(
    source: &DownsampleSource<'_>,
    x0: usize,
    y0: usize,
    crop_w: usize,
    crop_h: usize,
    out_w: usize,
    out_h: usize,
    oy: usize,
    row: &mut [u8],
    lod: u32,
) {
    let sy0 = (oy * crop_h) / out_h;
    let sy1 = (((oy + 1) * crop_h) / out_h).max(sy0 + 1).min(crop_h);
    let (ay0, ay1) = (y0 + sy0, y0 + sy1);
    for ox in 0..out_w {
        let sx0 = (ox * crop_w) / out_w;
        let sx1 = (((ox + 1) * crop_w) / out_w).max(sx0 + 1).min(crop_w);
        let (ax0, ax1) = (x0 + sx0, x0 + sx1);
        let mut sums = [0u64; 4];
        let mut weight = 0u64;
        for my in (ay0 >> lod)..(((ay1 - 1) >> lod) + 1) {
            let wy = ((my + 1) << lod).min(ay1) - (my << lod).max(ay0);
            for mx in (ax0 >> lod)..(((ax1 - 1) >> lod) + 1) {
                let wx = ((mx + 1) << lod).min(ax1) - (mx << lod).max(ax0);
                let covered = (wx * wy) as u64;
                let pixel = source.mip_pixel(mx as u32, my as u32, lod);
                for channel in 0..4 {
                    sums[channel] += pixel[channel] as u64 * covered;
                }
                weight += covered;
            }
        }
        let at = ox * 4;
        for channel in 0..4 {
            row[at + channel] = ((sums[channel] + weight / 2) / weight) as u8;
        }
    }
}

#[allow(clippy::too_many_arguments)] // one geometric record plus the destination row
fn downsample_row_at(
    source: &DownsampleSource<'_>,
    source_width: usize,
    x0: usize,
    y0: usize,
    crop_w: usize,
    crop_h: usize,
    out_w: usize,
    out_h: usize,
    lod: u32,
    oy: usize,
    row: &mut [u8],
) {
    if lod == 0 {
        downsample_row(
            source,
            source_width,
            x0,
            y0,
            crop_w,
            crop_h,
            out_w,
            out_h,
            oy,
            row,
        );
    } else {
        downsample_row_mip(source, x0, y0, crop_w, crop_h, out_w, out_h, oy, row, lod);
    }
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)] // source/crop/destination are one geometric record
pub(crate) fn downsample_premultiplied(
    source: &[u8],
    source_width: usize,
    source_height: usize,
    x0: i64,
    y0: i64,
    crop_w: usize,
    crop_h: usize,
    out_w: usize,
    out_h: usize,
) -> Result<Vec<u8>, String> {
    downsample_source(
        DownsampleSource::Rows(source),
        source_width,
        source_height,
        x0,
        y0,
        crop_w,
        crop_h,
        out_w,
        out_h,
    )
}

/// Downsample the sparse canonical grid without materializing it row-major.
pub(crate) fn downsample_premultiplied_tiles(
    grid: &photrez_core::raster::state_node::TileGrid,
    out_w: usize,
    out_h: usize,
) -> Result<Vec<u8>, String> {
    let (width, height) = (grid.width() as usize, grid.height() as usize);
    downsample_source(
        DownsampleSource::Tiles(grid),
        width,
        height,
        0,
        0,
        width,
        height,
        out_w,
        out_h,
    )
}

#[allow(clippy::too_many_arguments)] // source/crop/destination are one geometric record
fn downsample_source(
    source: DownsampleSource<'_>,
    source_width: usize,
    source_height: usize,
    x0: i64,
    y0: i64,
    crop_w: usize,
    crop_h: usize,
    out_w: usize,
    out_h: usize,
) -> Result<Vec<u8>, String> {
    if out_w == 0 || out_h == 0 || crop_w == 0 || crop_h == 0 {
        return Err("preview downsample dimensions are zero".to_owned());
    }
    match &source {
        #[cfg(test)]
        DownsampleSource::Rows(bytes) => {
            let expected = source_width
                .checked_mul(source_height)
                .and_then(|pixels| pixels.checked_mul(4))
                .ok_or_else(|| "preview source size overflow".to_owned())?;
            if bytes.len() != expected {
                return Err("preview source buffer length mismatch".to_owned());
            }
        }
        DownsampleSource::Tiles(grid) => {
            if grid.width() as usize != source_width || grid.height() as usize != source_height {
                return Err("preview source grid dimensions mismatch".to_owned());
            }
        }
    }
    let x0 = usize::try_from(x0).map_err(|_| "preview source x is negative".to_owned())?;
    let y0 = usize::try_from(y0).map_err(|_| "preview source y is negative".to_owned())?;
    if x0.saturating_add(crop_w) > source_width || y0.saturating_add(crop_h) > source_height {
        return Err("preview source crop is outside the layer".to_owned());
    }
    // Mip levels exist only for the tile source; the row reference stays exact.
    let lod = match &source {
        #[cfg(test)]
        DownsampleSource::Rows(_) => 0,
        DownsampleSource::Tiles(_) => preview_lod(out_w, out_h, crop_w, crop_h),
    };

    let row_bytes = out_w * 4;
    let mut out = vec![0u8; out_h * row_bytes];
    let workers = if out_w.saturating_mul(out_h) < DOWNSAMPLE_PARALLEL_MIN {
        1
    } else {
        std::thread::available_parallelism()
            .map(|count| count.get())
            .unwrap_or(1)
            .min(DOWNSAMPLE_MAX_WORKERS)
            .min(out_h)
            .max(1)
    };
    if workers > 1 {
        let band_rows = out_h.div_ceil(workers);
        let source = &source;
        std::thread::scope(|scope| {
            for (band_index, band) in out.chunks_mut(band_rows * row_bytes).enumerate() {
                let first_row = band_index * band_rows;
                scope.spawn(move || {
                    for (row_index, row) in band.chunks_mut(row_bytes).enumerate() {
                        downsample_row_at(
                            source,
                            source_width,
                            x0,
                            y0,
                            crop_w,
                            crop_h,
                            out_w,
                            out_h,
                            lod,
                            first_row + row_index,
                            row,
                        );
                    }
                });
            }
        });
    } else {
        for (oy, row) in out.chunks_mut(row_bytes).enumerate() {
            downsample_row_at(
                &source,
                source_width,
                x0,
                y0,
                crop_w,
                crop_h,
                out_w,
                out_h,
                lod,
                oy,
                row,
            );
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests;
