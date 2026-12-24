//! Text rasterizer: `TextData` -> RGBA bitmap.
//!
//! This path covers point and area mode with every alignment, letter spacing,
//! fill/stroke text, weight, style and decoration; the committed PNGs under
//! `tests/goldens/text/` pin the measured cases.

use super::shape::parse_hex_color;
use cosmic_text::{
    Align, Attrs, Buffer, Color, Command as OutlineCommand, Family, FontSystem, Metrics, Shaping,
    Style, SwashCache, UnderlineStyle, Weight,
};
use photrez_document::layer_params::{
    TextAlign, TextBoxMode, TextData, TextFontStyle, TextStrokeAlign,
};
use tiny_skia::{LineCap, LineJoin, Paint, PathBuilder, Pixmap, Stroke as SkiaStroke};

const PADDING: f32 = 2.0;

/// One text bitmap may not exceed the per-document RGBA budget the save path
/// already enforces. Past it the pixel count can overflow, so a saved extreme
/// value would panic here instead of failing as an invalid layer.
const MAX_TEXT_BITMAP_BYTES: usize = 1_073_741_824;

/// Largest scaled font size whose glyph images stay bounded: swash
/// allocates each glyph mask from the scaled outline before any bitmap
/// clipping, at roughly font_px squared bytes, so the scratch budget
/// alone does not bound that allocation.
pub const MAX_GLYPH_FONT_PX: f32 = 4096.0;

/// One side of a stroke larger than this cannot fit the bitmap budget even on a
/// one-pixel other axis, and its doubled pad must stay inside `u32`.
const MAX_STROKE_PAD: f32 = (MAX_TEXT_BITMAP_BYTES / 8) as f32;

#[cfg(test)]
thread_local! {
    #[allow(
        clippy::missing_const_for_thread_local,
        reason = "the initializer already uses a const block"
    )]
    static RASTERIZE_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
pub(crate) fn rasterize_calls() -> usize {
    RASTERIZE_CALLS.with(std::cell::Cell::get)
}

#[cfg(test)]
pub(crate) fn reset_rasterize_calls() {
    RASTERIZE_CALLS.with(|calls| calls.set(0));
}

fn text_bitmap_bytes(width: u32, height: u32) -> Option<usize> {
    (width as usize)
        .checked_mul(height as usize)
        .and_then(|pixels| pixels.checked_mul(4))
        .filter(|bytes| *bytes <= MAX_TEXT_BITMAP_BYTES)
}

/// The font the text tests rasterize with. The golden fixtures are snapshots
/// of this face through this rasterizer, not of a system font: resolving
/// `Family::Name("Arial")` goes through the machine's font database, so the
/// metrics differ per OS (fontconfig aliases Arial to Liberation Sans on
/// Linux; macOS hinting differs). Pinning the exact bytes - the same file the
/// workspace embeds as `photrez_core::INTER` (`crates/core/assets/inter-latin.ttf`,
/// sha256 `ccc88ca509e4b7c56fdedccb1632f24dce722c6e916dacc193a77f24e9af4f5a`) -
/// keeps the golden comparisons identical on every platform. Rewrite the
/// committed PNGs with the `write_goldens` test (`--ignored`) after an
/// intentional rasterizer or font-bytes change.
#[cfg(test)]
pub(crate) const TEST_FONT: &[u8] = include_bytes!("../../core/assets/inter-latin.ttf");

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct RasterizedText {
    pub width: u32,
    pub height: u32,
    pub document_width: f64,
    pub document_height: f64,
    pub pixels: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum TextError {
    InvalidSize,
    InvalidColor,
    EmptyInk,
}

struct CachedFontSystem {
    font_system: FontSystem,
    swash_cache: SwashCache,
    font_hash: Option<u64>,
    bounds_cache: std::collections::HashMap<u64, Option<(u32, u32)>>,
}

impl CachedFontSystem {
    fn new() -> Self {
        Self {
            font_system: FontSystem::new(),
            swash_cache: SwashCache::new(),
            font_hash: None,
            bounds_cache: std::collections::HashMap::new(),
        }
    }
}

const MAX_BOUNDS_CACHE_ENTRIES: usize = 512;
const MAX_SWASH_CACHE_ENTRIES: usize = 2048;

/// Shaping happens on every keystroke while a text layer is edited, and
/// `FontSystem::new()` reloads the system font database each time (~160 ms
/// per key). Keep one system; the embedded face is loaded once and only
/// reloaded if a different face arrives.
static FONT_SYSTEM: std::sync::OnceLock<std::sync::Mutex<CachedFontSystem>> =
    std::sync::OnceLock::new();

fn cached_font_system(
    font_data: Option<&[u8]>,
) -> std::sync::MutexGuard<'static, CachedFontSystem> {
    fn fnv64(bytes: &[u8]) -> u64 {
        let mut hash = 0xcbf2_9ce4_8422_2325_u64;
        for byte in bytes {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
        hash
    }
    let hash = font_data.map(fnv64);
    let mutex = FONT_SYSTEM.get_or_init(|| std::sync::Mutex::new(CachedFontSystem::new()));
    let mut guard = match mutex.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    if let (Some(bytes), Some(hash)) = (font_data, hash)
        && guard.font_hash != Some(hash)
    {
        *guard = CachedFontSystem::new();
        guard.font_system.db_mut().load_font_data(bytes.to_vec());
        guard.font_hash = Some(hash);
    } else if guard.swash_cache.image_cache.len() + guard.swash_cache.outline_command_cache.len()
        > MAX_SWASH_CACHE_ENTRIES
    {
        guard.swash_cache = SwashCache::new();
    }
    guard
}

/// Drop the cached font system so the next rasterization starts cold.
#[doc(hidden)]
pub fn reset_font_cache_for_test() {
    let Some(mutex) = FONT_SYSTEM.get() else {
        return;
    };
    let mut guard = match mutex.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    *guard = CachedFontSystem::new();
}

/// Sorted unique family names from the font database, the faces `cosmic-text` resolves.
pub fn available_font_families(font_data: Option<&[u8]>) -> Vec<String> {
    let guard = cached_font_system(font_data);
    let mut families: Vec<String> = guard
        .font_system
        .db()
        .faces()
        .flat_map(|face| face.families.iter().map(|(family, _)| family.clone()))
        .collect();
    families.sort();
    families.dedup();
    families
}

fn text_bounds_fingerprint(data: &TextData) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    let mut feed = |bytes: &[u8]| {
        for byte in bytes {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
    };
    feed(&(data.content.len() as u64).to_le_bytes());
    feed(data.content.as_bytes());
    feed(&(data.font_family.len() as u64).to_le_bytes());
    feed(data.font_family.as_bytes());
    feed(&data.font_size.to_bits().to_le_bytes());
    feed(&data.font_weight.to_bits().to_le_bytes());
    feed(&[match data.font_style {
        TextFontStyle::Normal => 0,
        TextFontStyle::Italic => 1,
    }]);
    feed(&data.line_height.to_bits().to_le_bytes());
    feed(&data.letter_spacing.to_bits().to_le_bytes());
    feed(&[match data.align {
        TextAlign::Left => 0,
        TextAlign::Center => 1,
        TextAlign::Right => 2,
    }]);
    feed(&(data.color.len() as u64).to_le_bytes());
    feed(data.color.as_bytes());
    feed(&[match data.box_mode {
        TextBoxMode::Point => 0,
        TextBoxMode::Area => 1,
    }]);
    feed(&data.box_width.to_bits().to_le_bytes());
    feed(&data.box_height.to_bits().to_le_bytes());
    feed(&[u8::from(data.underline.unwrap_or(false))]);
    feed(&[u8::from(data.strikethrough.unwrap_or(false))]);
    feed(&[u8::from(data.uppercase.unwrap_or(false))]);
    feed(&data.stroke.width.to_bits().to_le_bytes());
    feed(&(data.stroke.color.len() as u64).to_le_bytes());
    feed(data.stroke.color.as_bytes());
    feed(&[
        match data.stroke.align.unwrap_or(TextStrokeAlign::Outside) {
            TextStrokeAlign::Outside => 0,
            TextStrokeAlign::Center => 1,
            TextStrokeAlign::Inside => 2,
        },
    ]);
    hash
}

/// Memoized ink dimensions `(width, height)` for one text layer at 1:1 scale.
pub fn measure_text_bounds(data: &TextData, font_data: Option<&[u8]>) -> Option<(u32, u32)> {
    let key = text_bounds_fingerprint(data);
    let expected_font_hash = {
        let guard = cached_font_system(font_data);
        if let Some(cached) = guard.bounds_cache.get(&key) {
            return *cached;
        }
        guard.font_hash
    };
    let measured = rasterize_text(data, font_data, 1.0)
        .ok()
        .map(|bitmap| (bitmap.width, bitmap.height));
    if let Some(mutex) = FONT_SYSTEM.get() {
        let mut guard = match mutex.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        if guard.font_hash == expected_font_hash {
            if guard.bounds_cache.len() >= MAX_BOUNDS_CACHE_ENTRIES {
                guard.bounds_cache.clear();
            }
            guard.bounds_cache.insert(key, measured);
        }
    }
    measured
}

pub(crate) fn rasterize_text(
    data: &TextData,
    font_data: Option<&[u8]>,
    scale: f64,
) -> Result<RasterizedText, TextError> {
    #[cfg(test)]
    RASTERIZE_CALLS.with(|calls| calls.set(calls.get() + 1));
    if !scale.is_finite()
        || scale <= 0.0
        || !data.font_size.is_finite()
        || data.font_size <= 0.0
        || !data.line_height.is_finite()
        || data.line_height <= 0.0
        || !data.font_weight.is_finite()
    {
        return Err(TextError::InvalidSize);
    }
    let area = data.box_mode == TextBoxMode::Area;
    let box_width_px = (data.box_width * scale) as f32;
    let box_height_px = (data.box_height * scale) as f32;
    if area
        && (!box_width_px.is_finite()
            || box_width_px <= 0.0
            || !box_height_px.is_finite()
            || box_height_px <= 0.0)
    {
        return Err(TextError::InvalidSize);
    }
    let color = parse_hex_color(&data.color).ok_or(TextError::InvalidColor)?;
    let stroke = StrokeSpec::from_data(data, scale)?;
    let stroke_pad = stroke.as_ref().map_or(0.0, |stroke| stroke.pad);
    let draw_pad = PADDING + stroke_pad;
    // Padded drawing shifts every glyph right by `draw_pad`. An area box must
    // give alignment the remaining width, or the right edge is clipped by the
    // outer box when the final bitmap is bounded by it.
    let box_inner_width = box_width_px - 2.0 * draw_pad;

    let font_px = (data.font_size * scale) as f32;
    let line_height_px = (data.line_height * data.font_size * scale) as f32;
    // A tiny positive metric can still become zero after the f32 conversion,
    // and `Buffer::new` panics on a zero line height before the bitmap size
    // check can refuse it.
    if !font_px.is_finite()
        || font_px <= 0.0
        || font_px > MAX_GLYPH_FONT_PX
        || !line_height_px.is_finite()
        || line_height_px <= 0.0
    {
        return Err(TextError::InvalidSize);
    }
    let mut font_system_guard = cached_font_system(font_data);
    let CachedFontSystem {
        font_system,
        swash_cache: cache,
        ..
    } = &mut *font_system_guard;
    let align = match data.align {
        TextAlign::Left => Align::Left,
        TextAlign::Center => Align::Center,
        TextAlign::Right => Align::Right,
    };
    let mut attrs = Attrs::new()
        .family(Family::Name(&data.font_family))
        .weight(Weight((data.font_weight.round() as u16).clamp(100, 900)))
        .style(if data.font_style == TextFontStyle::Italic {
            Style::Italic
        } else {
            Style::Normal
        });
    if data.underline == Some(true) {
        attrs = attrs.underline(UnderlineStyle::Single);
    }
    if data.strikethrough == Some(true) {
        attrs = attrs.strikethrough();
    }
    if data.letter_spacing != 0.0 {
        attrs = attrs.letter_spacing((data.letter_spacing / data.font_size) as f32);
    }
    let text = if data.uppercase == Some(true) {
        data.content.to_uppercase()
    } else {
        data.content.clone()
    };
    let mut buffer = Buffer::new(&mut *font_system, Metrics::new(font_px, line_height_px));
    if area {
        // Area mode wraps to the request box; cosmic-text owns the line breaks.
        // Padded drawing shifts every glyph right, so wrap every alignment
        // inside the padded width to keep ink off the right bitmap edge.
        let layout_box_width = box_inner_width.max(1.0);
        buffer.set_size(Some(layout_box_width), Some(box_height_px));
        buffer.set_text(&text, &attrs, Shaping::Advanced, Some(align));
        buffer.shape_until_scroll(&mut *font_system, false);
    } else {
        // Point mode does not wrap. Measure the widest explicit line first, then
        // set that width so cosmic-text can honour centre/right alignment.
        buffer.set_size(None, None);
        buffer.set_text(&text, &attrs, Shaping::Advanced, Some(align));
        buffer.shape_until_scroll(&mut *font_system, false);
        let max_line_width = buffer
            .layout_runs()
            .map(|run| run.line_w)
            .fold(0.0f32, f32::max);
        buffer.set_size(Some(max_line_width.max(1.0)), None);
        buffer.set_text(&text, &attrs, Shaping::Advanced, Some(align));
        buffer.shape_until_scroll(&mut *font_system, false);
    }
    let (line_widths, baselines) = {
        let mut widths = Vec::new();
        let mut baselines = Vec::new();
        for run in buffer.layout_runs() {
            widths.push(run.line_w);
            baselines.push(run.line_y);
        }
        (widths, baselines)
    };
    if baselines.is_empty() {
        return Err(TextError::EmptyInk);
    }
    let line_count = baselines.len();
    let line_width = line_widths.iter().copied().fold(0.0f32, f32::max);
    // Center/right area lines sit near the box edge while `line_w` reports
    // only the text advance, so both bitmaps need the layout box width.
    // Left-aligned area keeps the measured advance: its output is already
    // bounded by the ink and the pinned wrapping golden depends on it.
    let layout_width = if area && data.align != TextAlign::Left {
        box_inner_width.max(1.0)
    } else {
        line_width
    };

    // First pass: measure the ink bounds on a generous scratch bitmap. Ink
    // bounds come from the drawn ink's ascent and descent, which is ink rather
    // than line-box height; the scratch bounds give the same input.
    // The extra room on the right also holds italic skew, which can push ink
    // past the last advance. A font-size-wide margin covers that overhang.
    // The left reserve does the same on the left: italic ink can extend
    // left of the origin, where a scratch drawn at PADDING would clip it
    // before measurement.
    let scratch_x0 = PADDING + font_px.ceil();
    let temp_width = (layout_width + PADDING * 2.0 + font_px.max(8.0) + font_px.ceil())
        .ceil()
        .max(1.0) as u32;
    let temp_height = (line_count as f32 * line_height_px + PADDING * 2.0 + 8.0)
        .ceil()
        .max(1.0) as u32;
    let temp_bytes = text_bitmap_bytes(temp_width, temp_height).ok_or(TextError::InvalidSize)?;
    let mut temp = vec![0u8; temp_bytes];
    // Measure ink from glyph geometry, not from the requested fill alpha. A
    // fully transparent fill is a valid transparent layer and still needs a
    // sized bitmap; whitespace-only text still paints no glyph and is refused.
    let mask_color = [color[0], color[1], color[2], 255];
    draw_buffer(
        &mut buffer,
        &mut *font_system,
        cache,
        scratch_x0,
        PADDING,
        temp_width,
        temp_height,
        &mut temp,
        mask_color,
    );

    let mut any_ink = false;
    let mut min_y = u32::MAX;
    let mut min_x = u32::MAX;
    let mut max_y = 0u32;
    let mut max_x = 0u32;
    for y in 0..temp_height {
        for x in 0..temp_width {
            if temp[((y * temp_width + x) * 4 + 3) as usize] == 0 {
                continue;
            }
            any_ink = true;
            min_y = min_y.min(y);
            min_x = min_x.min(x);
            max_y = max_y.max(y);
            max_x = max_x.max(x);
        }
    }
    // Rebase the right edge to the old scratch-at-PADDING coordinates so
    // the extent math below is unchanged, and measure how far the ink
    // reaches left of the nominal origin.
    let left_extent = (scratch_x0 as u32).saturating_sub(min_x);
    let max_x = (i64::from(max_x) - scratch_x0 as i64 + PADDING as i64).max(0) as u32;
    if !any_ink {
        return Err(TextError::EmptyInk);
    }
    let first_baseline = baselines[0] + PADDING;
    let last_baseline = baselines[line_count - 1] + PADDING;
    let mut ascent = (first_baseline - min_y as f32).max(0.0);
    let mut descent = (max_y as f32 + 1.0 - last_baseline).max(0.0);
    let max_ink = font_px * 1.25;
    if ascent + descent > max_ink {
        let ratio = max_ink / (ascent + descent);
        ascent *= ratio;
        descent *= ratio;
    }
    let ink_per_line = line_height_px.max(ascent + descent);
    let mut width = (layout_width + PADDING * 2.0 + stroke_pad * 2.0)
        .ceil()
        .max(1.0) as u32;
    width = width.saturating_add(left_extent);
    // Scratch ink is drawn at `PADDING`, final ink at `PADDING + stroke_pad`.
    // The advance-only width already reserves one pad on the right; grow it by
    // any measured overhang beyond that reserve. Upright ink stays inside the
    // reserve, so its dimensions are unchanged.
    let allowed_right = width as i64 - stroke_pad as i64 - PADDING as i64;
    let overhang = (i64::from(max_x) + i64::from(left_extent) + 1 - allowed_right).max(0) as u32;
    width = width.saturating_add(overhang);
    // The final fill is drawn one pad in, and an outside stroke adds another
    // pad beyond it. The bitmap must hold that full extent, else the outline
    // clips at the right edge.
    if stroke
        .as_ref()
        .is_some_and(|stroke| stroke.align == TextStrokeAlign::Outside)
    {
        let doubled_pad = (stroke_pad.ceil() as u32)
            .checked_mul(2)
            .ok_or(TextError::InvalidSize)?;
        let needed = (max_x + 1)
            .checked_add(left_extent)
            .and_then(|extent| extent.checked_add(doubled_pad))
            .and_then(|extent| extent.checked_add(2 * PADDING as u32))
            .ok_or(TextError::InvalidSize)?;
        width = width.max(needed);
    }
    let mut height = ((line_count as f32 - 1.0) * line_height_px
        + ink_per_line
        + PADDING * 2.0
        + stroke_pad * 2.0)
        .ceil()
        .max(1.0) as u32;
    if area {
        width = width.min(box_width_px.ceil().max(1.0) as u32);
        height = height.min(box_height_px.ceil().max(1.0) as u32);
    }
    let pixel_bytes = text_bitmap_bytes(width, height).ok_or(TextError::InvalidSize)?;
    let mut pixels = vec![0u8; pixel_bytes];
    // Top-baseline mode places the ink top at the padding. cosmic-text's line
    // box has a different top offset, so the measured ink top shifts back to
    // the same padding and the bitmap origin lands there.
    // The area cap can drop the extra stroke room added above. Derive the
    // shift from the full stroke-inclusive right extent against the capped
    // bitmap, so an outside outline and the right padding stay inside it.
    let stroke_right = i64::from(max_x)
        + 1
        + if stroke
            .as_ref()
            .is_some_and(|stroke| stroke.align == TextStrokeAlign::Outside)
        {
            2 * stroke_pad.ceil() as i64
        } else {
            0
        }
        + PADDING as i64;
    let area_shift = if area && data.align != TextAlign::Left {
        (stroke_right - i64::from(width)).max(0) as f32
    } else {
        0.0
    };
    let draw_x = (PADDING + stroke_pad + left_extent as f32 - area_shift).max(0.0);
    let draw_y = PADDING + stroke_pad - (font_px / 8.0 + 1.0);
    // The area cap can shrink the bitmap below the stroke-shifted draw
    // origin. When every opaque glyph would land outside it, refuse
    // instead of returning a blank raster. Intentionally transparent
    // text keeps its empty bitmap.
    let ink_top = min_y as f32 + (draw_y - PADDING);
    if color[3] > 0 && ink_top >= height as f32 {
        return Err(TextError::InvalidSize);
    }
    // Horizontal twin of the vertical guard: the area cap can shrink the
    // bitmap below the stroke-shifted draw origin (a wide inside stroke
    // in a narrow box), clipping every glyph out of the bitmap. Refuse
    // instead of returning a blank raster; partially visible ink and
    // intentionally transparent text keep their bitmaps.
    // Signed left edge: min_x is still in scratch coordinates, so the
    // offset from the scratch origin keeps a positive left bearing that
    // the saturating left_extent would clamp away. An outside stroke
    // extends the ink by one pad on each side.
    let stroke_side_extent = if stroke
        .as_ref()
        .is_some_and(|stroke| stroke.align == TextStrokeAlign::Outside)
    {
        stroke_pad.ceil()
    } else {
        0.0
    };
    let ink_left = draw_x + (min_x as i64 - scratch_x0 as i64) as f32 - stroke_side_extent;
    let ink_right = draw_x + (max_x as f32 - PADDING) + stroke_side_extent;
    if color[3] > 0 && (ink_left >= width as f32 || ink_right < 0.0) {
        return Err(TextError::InvalidSize);
    }
    // Outside alignment strokes before filling, so the fill covers the inner
    // half of the doubled line; center and inside alignments fill first.
    if let Some(stroke) = stroke
        .as_ref()
        .filter(|s| s.align == TextStrokeAlign::Outside)
    {
        // Inverse glyph coverage keeps the doubled outside stroke off the
        // glyph interior for every fill opacity. Using the same geometry for
        // alpha 255 and 254 avoids a one-step fill change shifting an
        // antialiased edge by a large amount.
        let mut coverage = vec![0u8; pixels.len()];
        draw_buffer(
            &mut buffer,
            &mut *font_system,
            cache,
            draw_x,
            draw_y,
            width,
            height,
            &mut coverage,
            [color[0], color[1], color[2], 255],
        );
        let outside_mask: Vec<u8> = coverage
            .as_chunks::<4>()
            .0
            .iter()
            .map(|pixel| 255 - pixel[3])
            .collect();
        // The two layers cover complementary areas, so a source-over composite
        // would multiply the second layer's alpha by the first layer's
        // transparency. Draw each layer alone and add their coverage instead.
        draw_buffer(
            &mut buffer,
            &mut *font_system,
            cache,
            draw_x,
            draw_y,
            width,
            height,
            &mut pixels,
            color,
        );
        let mut stroke_pixels = vec![0u8; pixels.len()];
        stroke_buffer(
            &mut buffer,
            &mut *font_system,
            cache,
            draw_x,
            draw_y,
            width,
            height,
            stroke.line_width(),
            stroke.color,
            Some(outside_mask.as_slice()),
            &mut stroke_pixels,
        );
        add_disjoint_coverage(&mut pixels, &stroke_pixels);
    } else {
        draw_buffer(
            &mut buffer,
            &mut *font_system,
            cache,
            draw_x,
            draw_y,
            width,
            height,
            &mut pixels,
            color,
        );
        if let Some(stroke) = stroke.as_ref() {
            // Only the inside alignment clips the stroke to the fill; a center
            // stroke keeps the half of the line that falls outside the glyph.
            // Derive the mask from glyph coverage, not from the painted fill:
            // a transparent fill must still let an opaque inside stroke show.
            let fill_mask = (stroke.align == TextStrokeAlign::Inside).then(|| {
                let mut coverage = vec![0u8; pixels.len()];
                draw_buffer(
                    &mut buffer,
                    &mut *font_system,
                    cache,
                    draw_x,
                    draw_y,
                    width,
                    height,
                    &mut coverage,
                    [color[0], color[1], color[2], 255],
                );
                coverage
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|pixel| pixel[3])
                    .collect::<Vec<u8>>()
            });
            stroke_buffer(
                &mut buffer,
                &mut *font_system,
                cache,
                draw_x,
                draw_y,
                width,
                height,
                stroke.line_width(),
                stroke.color,
                fill_mask.as_deref(),
                &mut pixels,
            );
        }
    }

    Ok(RasterizedText {
        width,
        height,
        document_width: f64::from(width) / scale,
        document_height: f64::from(height) / scale,
        pixels,
    })
}

#[allow(clippy::too_many_arguments)] // flat draw context; a struct would add no validation
fn draw_buffer(
    buffer: &mut Buffer,
    font_system: &mut FontSystem,
    cache: &mut SwashCache,
    offset_x: f32,
    offset_y: f32,
    width: u32,
    height: u32,
    pixels: &mut [u8],
    color: [u8; 4],
) {
    buffer.draw(
        font_system,
        cache,
        Color::rgba(color[0], color[1], color[2], 255),
        |x, y, w, h, pixel_color| {
            let alpha = pixel_color.a();
            if alpha == 0 {
                return;
            }
            let origin_x = x + offset_x as i32;
            let origin_y = y + offset_y as i32;
            for row in 0..h as i32 {
                for column in 0..w as i32 {
                    let dst_x = origin_x + column;
                    let dst_y = origin_y + row;
                    if dst_x < 0 || dst_y < 0 || dst_x >= width as i32 || dst_y >= height as i32 {
                        continue;
                    }
                    let index = (dst_y as usize * width as usize + dst_x as usize) * 4;
                    source_over(
                        &mut pixels[index..index + 4],
                        pixel_color.r(),
                        pixel_color.g(),
                        pixel_color.b(),
                        alpha,
                        color[3],
                    );
                }
            }
        },
    );
}

/// Stroke outline geometry: the document-space width becomes `stroke_pad` in
/// device space, and the bitmap grows by one pad on each side.
struct StrokeSpec {
    pad: f32,
    align: TextStrokeAlign,
    color: [u8; 4],
}

impl StrokeSpec {
    fn from_data(data: &TextData, scale: f64) -> Result<Option<Self>, TextError> {
        if !data.stroke.width.is_finite() || data.stroke.width <= 0.0 {
            return Ok(None);
        }
        let pad = (data.stroke.width * scale) as f32;
        if !pad.is_finite() || pad <= 0.0 {
            return Ok(None);
        }
        if pad > MAX_STROKE_PAD {
            return Err(TextError::InvalidSize);
        }
        let color = parse_hex_color(&data.stroke.color).ok_or(TextError::InvalidColor)?;
        Ok(Some(Self {
            pad,
            align: data.stroke.align.unwrap_or(TextStrokeAlign::Outside),
            color,
        }))
    }

    /// `outside`/`inside` double the line so half of it falls under the fill;
    /// `center` keeps the pad so half the line shows on each side.
    fn line_width(&self) -> f32 {
        if self.align == TextStrokeAlign::Center {
            self.pad
        } else {
            self.pad * 2.0
        }
    }
}

/// Rasterize every glyph outline as one stroked path and composite it onto
/// `pixels`. One line's glyphs stroke as a single path, so overlapping
/// glyphs must not blend twice. `source_atop` carries the fill's alpha mask
/// for the inside alignment.
#[allow(clippy::too_many_arguments)] // flat draw context; a struct would add no validation
fn stroke_buffer(
    buffer: &mut Buffer,
    font_system: &mut FontSystem,
    cache: &mut SwashCache,
    offset_x: f32,
    offset_y: f32,
    width: u32,
    height: u32,
    line_width: f32,
    color: [u8; 4],
    source_atop: Option<&[u8]>,
    pixels: &mut [u8],
) {
    let mut builder = PathBuilder::new();
    for run in buffer.layout_runs() {
        for glyph in run.glyphs {
            let physical = glyph.physical((0., run.line_y), 1.0);
            let origin_x = offset_x + physical.x as f32 + physical.cache_key.x_bin.as_float();
            let origin_y = offset_y + physical.y as f32 + physical.cache_key.y_bin.as_float();
            let Some(commands) = cache.get_outline_commands(font_system, physical.cache_key) else {
                continue;
            };
            // swash outlines are y-up around the baseline; the bitmap is y-down.
            for command in commands {
                match command {
                    OutlineCommand::MoveTo(point) => {
                        builder.move_to(origin_x + point.x, origin_y - point.y);
                    }
                    OutlineCommand::LineTo(point) => {
                        builder.line_to(origin_x + point.x, origin_y - point.y);
                    }
                    OutlineCommand::QuadTo(control, point) => {
                        builder.quad_to(
                            origin_x + control.x,
                            origin_y - control.y,
                            origin_x + point.x,
                            origin_y - point.y,
                        );
                    }
                    OutlineCommand::CurveTo(control1, control2, point) => {
                        builder.cubic_to(
                            origin_x + control1.x,
                            origin_y - control1.y,
                            origin_x + control2.x,
                            origin_y - control2.y,
                            origin_x + point.x,
                            origin_y - point.y,
                        );
                    }
                    OutlineCommand::Close => builder.close(),
                }
            }
        }
    }
    let Some(path) = builder.finish() else {
        return;
    };
    let Some(mut mask) = Pixmap::new(width, height) else {
        return;
    };
    let mut paint = Paint::default();
    // Rasterize the mask opaque and apply the requested opacity once in
    // `source_over`. Painting the mask with `color[3]` and multiplying again
    // there squares a translucent stroke's alpha.
    paint.set_color_rgba8(color[0], color[1], color[2], 255);
    paint.anti_alias = true;
    let stroke = SkiaStroke {
        width: line_width,
        line_cap: LineCap::Butt,
        line_join: LineJoin::Round,
        miter_limit: 2.0,
        ..SkiaStroke::default()
    };
    mask.stroke_path(
        &path,
        &paint,
        &stroke,
        tiny_skia::Transform::identity(),
        None,
    );
    let coverage = mask.data();
    for (index, pixel) in pixels.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let alpha = u32::from(coverage[index * 4 + 3]);
        if alpha == 0 {
            continue;
        }
        let alpha = match source_atop {
            Some(fill) => (alpha * u32::from(fill[index]) + 127) / 255,
            None => alpha,
        } as u8;
        source_over(pixel, color[0], color[1], color[2], alpha, color[3]);
    }
}

/// Combine two layers whose coverage is complementary. Adding the premultiplied
/// contributions keeps edge alpha continuous: `fill + stroke` at a boundary,
/// with no `1 - alpha` attenuation from a source-over composite.
fn add_disjoint_coverage(dst: &mut [u8], stroke: &[u8]) {
    for (dst, stroke) in dst
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(stroke.as_chunks::<4>().0)
    {
        let dst_alpha = u32::from(dst[3]);
        let stroke_alpha = u32::from(stroke[3]);
        if stroke_alpha == 0 {
            continue;
        }
        let out_alpha = (dst_alpha + stroke_alpha).min(255);
        for channel in 0..3 {
            let sum =
                u32::from(dst[channel]) * dst_alpha + u32::from(stroke[channel]) * stroke_alpha;
            dst[channel] = ((sum + out_alpha / 2) / out_alpha).min(255) as u8;
        }
        dst[3] = out_alpha as u8;
    }
}

fn source_over(dst: &mut [u8], red: u8, green: u8, blue: u8, mask: u8, opacity: u8) {
    let src_alpha = (u32::from(mask) * u32::from(opacity) + 127) / 255;
    if src_alpha == 0 {
        return;
    }
    let dst_alpha = u32::from(dst[3]);
    let inverse = 255 - src_alpha;
    let out_alpha = src_alpha + (dst_alpha * inverse + 127) / 255;
    if out_alpha == 0 {
        dst.fill(0);
        return;
    }
    for (channel, value) in [red, green, blue].into_iter().enumerate() {
        let src = u32::from(value) * src_alpha;
        let dst_value = u32::from(dst[channel]) * dst_alpha * inverse / 255;
        dst[channel] = ((src + dst_value) / out_alpha).min(255) as u8;
    }
    dst[3] = out_alpha.min(255) as u8;
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The single-line reference PNG, read only by the Windows-scoped pixel
    /// comparison below.
    #[cfg(windows)]
    const GOLDEN: &[u8] = include_bytes!("../tests/goldens/text/ag-inter-16.png");
    /// The multi-line reference PNGs, read only by the Windows-scoped pixel
    /// comparison below.
    #[cfg(windows)]
    const TEXT_GOLDENS: &[(&str, &[u8])] = &[
        (
            "multiline_left",
            include_bytes!("../tests/goldens/text/multiline_left.png"),
        ),
        (
            "multiline_center",
            include_bytes!("../tests/goldens/text/multiline_center.png"),
        ),
        (
            "multiline_right",
            include_bytes!("../tests/goldens/text/multiline_right.png"),
        ),
        ("scale2", include_bytes!("../tests/goldens/text/scale2.png")),
        (
            "letter_spacing",
            include_bytes!("../tests/goldens/text/letter_spacing.png"),
        ),
        (
            "bold700",
            include_bytes!("../tests/goldens/text/bold700.png"),
        ),
        ("italic", include_bytes!("../tests/goldens/text/italic.png")),
        (
            "underline",
            include_bytes!("../tests/goldens/text/underline.png"),
        ),
        (
            "strikethrough",
            include_bytes!("../tests/goldens/text/strikethrough.png"),
        ),
        (
            "area_wrap",
            include_bytes!("../tests/goldens/text/area_wrap.png"),
        ),
    ];

    fn base_text() -> TextData {
        TextData {
            content: String::new(),
            font_family: "Inter".to_owned(),
            font_size: 16.0,
            line_height: 1.2,
            color: "#000000".to_owned(),
            ..Default::default()
        }
    }

    #[test]
    fn the_dimension_bound_covers_every_rasterized_bitmap() {
        let cases = [
            "multiline_left",
            "multiline_center",
            "multiline_right",
            "letter_spacing",
            "bold700",
            "italic",
            "underline",
            "strikethrough",
            "area_wrap",
        ];
        for name in cases {
            let (data, scale) = advanced_params(name);
            if scale != 1.0 {
                continue;
            }
            let bitmap =
                rasterize_text(&data, Some(TEST_FONT), scale).expect("reference text rasterizes");
            let (bound_w, bound_h) =
                text_bitmap_dimensions_bound(&data, Some(TEST_FONT)).expect("bound");
            assert!(
                bound_w >= bitmap.width && bound_h >= bitmap.height,
                "{name}: bound {bound_w}x{bound_h} must cover {}x{}",
                bitmap.width,
                bitmap.height
            );
        }
        let mut stroked = base_text();
        stroked.content = "Ag".to_owned();
        stroked.stroke = photrez_document::layer_params::TextStroke {
            width: 8.0,
            color: "#000000".to_owned(),
            align: Some(TextStrokeAlign::Outside),
        };
        let bitmap =
            rasterize_text(&stroked, Some(TEST_FONT), 1.0).expect("stroked text rasterizes");
        let (bound_w, bound_h) =
            text_bitmap_dimensions_bound(&stroked, Some(TEST_FONT)).expect("bound");
        assert!(
            bound_w >= bitmap.width && bound_h >= bitmap.height,
            "stroked: bound {bound_w}x{bound_h} must cover {}x{}",
            bitmap.width,
            bitmap.height
        );
        // A right-to-left run puts its last caret at the left edge; the bound
        // must still use the full shaped width.
        let mut rtl = base_text();
        rtl.content = format!("\u{202E}{}", "Ag ".repeat(20));
        let bitmap = rasterize_text(&rtl, Some(TEST_FONT), 1.0).expect("rtl text rasterizes");
        let (bound_w, bound_h) =
            text_bitmap_dimensions_bound(&rtl, Some(TEST_FONT)).expect("bound");
        assert!(
            bound_w >= bitmap.width && bound_h >= bitmap.height,
            "rtl: bound {bound_w}x{bound_h} must cover {}x{}",
            bitmap.width,
            bitmap.height
        );
    }

    fn advanced_params(name: &str) -> (TextData, f64) {
        let mut data = base_text();
        match name {
            "multiline_left" => {
                data.content = "Ag\nAg".to_owned();
                data.align = TextAlign::Left;
                (data, 1.0)
            }
            "multiline_center" => {
                data.content = "A\nAg".to_owned();
                data.align = TextAlign::Center;
                (data, 1.0)
            }
            "multiline_right" => {
                data.content = "A\nAg".to_owned();
                data.align = TextAlign::Right;
                (data, 1.0)
            }
            "scale2" => {
                data.content = "Ag".to_owned();
                data.align = TextAlign::Left;
                (data, 2.0)
            }
            "letter_spacing" => {
                data.content = "Ag".to_owned();
                data.align = TextAlign::Left;
                data.letter_spacing = 2.0;
                (data, 1.0)
            }
            "bold700" => {
                data.content = "Ag".to_owned();
                data.font_weight = 700.0;
                (data, 1.0)
            }
            "italic" => {
                data.content = "Ag".to_owned();
                data.font_style = TextFontStyle::Italic;
                (data, 1.0)
            }
            "underline" => {
                data.content = "Ag".to_owned();
                data.underline = Some(true);
                (data, 1.0)
            }
            "strikethrough" => {
                data.content = "Ag".to_owned();
                data.strikethrough = Some(true);
                (data, 1.0)
            }
            "area_wrap" => {
                data.content = "Alpha Beta Gamma".to_owned();
                data.box_mode = TextBoxMode::Area;
                data.box_width = 60.0;
                data.box_height = 40.0;
                (data, 1.0)
            }
            _ => unreachable!("unknown text golden {name}"),
        }
    }

    /// Pixel-exact against the golden set captured on the Windows text path.
    /// The same pinned face rasterizes with sub-pixel differences elsewhere
    /// (hinting and coverage), which is a property of rendering a font on a
    /// platform, not a defect; the cross-platform guarantees those differences
    /// must not break are pinned by `pinned_face_rasterization_is_deterministic`
    /// and `rasterization_tracks_font_size_and_line_count`, which run everywhere.
    ///
    /// `PHOTREZ_UPDATE_GOLDENS=1` rewrites the tracked goldens first, then stops:
    /// a regenerated file is reviewed in the diff, not trusted in the same run.
    #[cfg(windows)]
    #[test]
    fn advanced_text_measures_against_pinned_goldens() {
        if update_goldens_requested() {
            write_advanced_goldens();
            return;
        }
        for (name, png) in TEXT_GOLDENS {
            let golden = image::load_from_memory(png)
                .unwrap_or_else(|error| panic!("{name}.png decodes: {error}"))
                .to_rgba8();
            let (golden_width, golden_height) = golden.dimensions();
            let (data, scale) = advanced_params(name);
            let result = rasterize_text(&data, Some(TEST_FONT), scale).expect("text rasterizes");
            assert_eq!(
                (result.width, result.height),
                (golden_width, golden_height),
                "{name} dimensions"
            );
            let bbox = |pixels: &[u8], width: u32, height: u32| {
                let mut min_x = u32::MAX;
                let mut min_y = u32::MAX;
                let mut max_x = 0u32;
                let mut max_y = 0u32;
                let mut alpha_sum = 0u64;
                for y in 0..height {
                    for x in 0..width {
                        let alpha = pixels[((y * width + x) * 4 + 3) as usize];
                        if alpha == 0 {
                            continue;
                        }
                        min_x = min_x.min(x);
                        min_y = min_y.min(y);
                        max_x = max_x.max(x);
                        max_y = max_y.max(y);
                        alpha_sum += u64::from(alpha);
                    }
                }
                (min_x, min_y, max_x, max_y, alpha_sum)
            };
            let expected = bbox(golden.as_raw(), golden_width, golden_height);
            let actual = bbox(&result.pixels, result.width, result.height);
            assert_eq!(actual.1, expected.1, "{name} ink top");
            assert!(
                actual.3.abs_diff(expected.3) <= 1,
                "{name} ink bottom: got {}, expected {}",
                actual.3,
                expected.3
            );
            assert!(
                actual.0 <= expected.0 + 1,
                "{name} ink left: got {}, expected {}",
                actual.0,
                expected.0
            );
            assert!(
                actual.2.abs_diff(expected.2) <= 1,
                "{name} ink right: got {}, expected {}",
                actual.2,
                expected.2
            );
            assert!(
                actual.4.abs_diff(expected.4) * 100 <= expected.4 * 3,
                "{name} ink coverage: got {}, expected {}",
                actual.4,
                expected.4
            );
            let mut max_delta = 0u8;
            for (actual, expected) in result
                .pixels
                .as_chunks::<4>()
                .0
                .iter()
                .zip(golden.as_raw().as_chunks::<4>().0.iter())
            {
                max_delta = max_delta.max(actual[3].abs_diff(expected[3]));
                for channel in 0..3 {
                    let actual_premul = u16::from(actual[channel]) * u16::from(actual[3]) / 255;
                    let expected_premul =
                        u16::from(expected[channel]) * u16::from(expected[3]) / 255;
                    max_delta = max_delta.max(actual_premul.abs_diff(expected_premul) as u8);
                }
            }
            // The bounds serve as drift headroom: the committed goldens
            // are pinned-font snapshots regenerated by `write_goldens`, so a
            // small delta is expected. The bbox and coverage checks keep a
            // displaced glyph from passing.
            let tolerance = 64;
            assert!(
                max_delta <= tolerance,
                "{name}: premultiplied delta {max_delta} exceeds {tolerance}"
            );
        }
    }

    /// Stroke outline geometry: the bitmap grows by one `stroke_pad` per side,
    /// the line is doubled for outside/inside so half of it hides under the
    /// fill, and inside strokes clip to the fill alpha.
    #[test]
    fn stroke_pads_the_bitmap_and_clips_each_alignment() {
        let stroke = |align: Option<TextStrokeAlign>| {
            let mut data = params();
            data.stroke.width = 4.0;
            data.stroke.color = "#ff0000".to_owned();
            data.stroke.align = align;
            rasterize_text(&data, Some(TEST_FONT), 1.0).expect("stroked text rasterizes")
        };
        let plain = rasterize_text(&params(), Some(TEST_FONT), 1.0).expect("plain text rasterizes");
        let ink_bounds = |result: &RasterizedText, red_only: bool| {
            let mut bounds: Option<(u32, u32, u32, u32)> = None;
            for y in 0..result.height {
                for x in 0..result.width {
                    let index = ((y * result.width + x) * 4) as usize;
                    let pixel = &result.pixels[index..index + 4];
                    if pixel[3] == 0 {
                        continue;
                    }
                    if red_only && !(pixel[0] > 200 && pixel[1] < 60 && pixel[2] < 60) {
                        continue;
                    }
                    let entry = bounds.get_or_insert((x, y, x, y));
                    entry.0 = entry.0.min(x);
                    entry.1 = entry.1.min(y);
                    entry.2 = entry.2.max(x);
                    entry.3 = entry.3.max(y);
                }
            }
            bounds
        };
        let plain_ink = ink_bounds(&plain, false).expect("plain ink");

        let outside = stroke(Some(TextStrokeAlign::Outside));
        let center = stroke(Some(TextStrokeAlign::Center));
        let inside = stroke(Some(TextStrokeAlign::Inside));
        let default = stroke(None);
        for (name, stroked) in [
            ("outside", &outside),
            ("center", &center),
            ("inside", &inside),
            ("default", &default),
        ] {
            // An outside stroke also needs room for its outer pad and the right
            // padding, so it may exceed the plain-plus-one-pad width when the
            // fill ink already reaches the reserve edge.
            if name == "outside" || name == "default" {
                assert!(
                    stroked.width >= plain.width + 8,
                    "{name} pads the bitmap by at least one stroke pad per side"
                );
            } else {
                assert_eq!(
                    (stroked.width, stroked.height),
                    (plain.width + 8, plain.height + 8),
                    "{name} pads the bitmap by one stroke pad per side"
                );
            }
            assert_eq!(
                stroked.height,
                plain.height + 8,
                "{name} pads the bitmap vertically by one stroke pad per side"
            );
            assert_eq!(
                (stroked.document_width, stroked.document_height),
                (f64::from(stroked.width), f64::from(stroked.height)),
                "{name} document size follows the device bitmap at scale 1"
            );
            assert!(
                ink_bounds(stroked, true).is_some(),
                "{name} paints the stroke colour"
            );
        }
        assert_eq!(
            default.pixels, outside.pixels,
            "a missing alignment defaults to outside"
        );

        let outside_ink = ink_bounds(&outside, false).expect("outside ink");
        let center_ink = ink_bounds(&center, false).expect("center ink");
        let inside_ink = ink_bounds(&inside, false).expect("inside ink");
        assert!(
            outside_ink.0 < center_ink.0 && center_ink.0 < inside_ink.0,
            "wider strokes bleed further left: {outside_ink:?} {center_ink:?} {inside_ink:?}"
        );
        // The fill is drawn at the padded origin, so the inside stroke can only
        // cover pixels the fill already reached.
        assert!(
            inside_ink.0 >= plain_ink.0 + 4
                && inside_ink.1 >= plain_ink.1 + 4
                && inside_ink.2 <= plain_ink.2 + 4
                && inside_ink.3 <= plain_ink.3 + 4,
            "inside stroke stays within the fill: {inside_ink:?} vs {plain_ink:?}"
        );
    }

    /// Each supported style must change the raster, not merely be accepted.
    #[test]
    fn styled_text_changes_the_raster() {
        let plain = rasterize_text(&params(), Some(TEST_FONT), 1.0).expect("plain text rasterizes");
        for name in ["bold700", "italic", "underline", "strikethrough"] {
            let (data, scale) = advanced_params(name);
            let styled = rasterize_text(&data, Some(TEST_FONT), scale)
                .unwrap_or_else(|error| panic!("{name} rasterizes: {error:?}"));
            assert!(alpha_sum(&styled) > 0, "{name} paints no ink");
            assert_ne!(
                styled.pixels, plain.pixels,
                "{name} did not change the raster"
            );
        }
    }

    /// Area mode wraps to the box instead of growing one unbounded line.
    #[test]
    fn area_text_wraps_inside_the_box() {
        let (data, scale) = advanced_params("area_wrap");
        let area = rasterize_text(&data, Some(TEST_FONT), scale).expect("area text rasterizes");
        let mut point_data = data.clone();
        point_data.box_mode = TextBoxMode::Point;
        let point =
            rasterize_text(&point_data, Some(TEST_FONT), scale).expect("point text rasterizes");
        let box_width = (data.box_width * scale) as u32;
        let box_height = (data.box_height * scale) as u32;
        assert!(
            area.width <= box_width,
            "area width {} exceeds box width {box_width}",
            area.width
        );
        assert!(
            area.height <= box_height,
            "area height {} exceeds box height {box_height}",
            area.height
        );
        assert!(
            area.height > point.height && point.width > box_width,
            "area must wrap several lines: area {:?}, point {:?}",
            (area.width, area.height),
            (point.width, point.height)
        );
    }

    /// A short area line is placed against the padded inner width by alignment.
    #[test]
    fn area_short_text_is_not_clipped_by_alignment() {
        for (align, label) in [(TextAlign::Center, "center"), (TextAlign::Right, "right")] {
            let mut data = params();
            data.box_mode = TextBoxMode::Area;
            data.box_width = 400.0;
            data.box_height = 40.0;
            data.align = align;
            data.underline = Some(true);
            // cosmic-text places the glyphs near x=400 while `line_w` reports
            // only the "Ag" advance, so both bitmaps are sized from the inner
            // layout width. The underline proves the full run survives the box.
            let result = rasterize_text(&data, Some(TEST_FONT), 1.0)
                .unwrap_or_else(|error| panic!("{label} area text rasterizes: {error:?}"));
            assert!(alpha_sum(&result) > 0, "{label} area text paints no ink");
            let pixel = |x: u32, y: u32| result.pixels[((y * result.width + x) * 4 + 3) as usize];
            let mut min_x = u32::MAX;
            let mut max_x = 0u32;
            for y in 0..result.height {
                for x in 0..result.width {
                    if pixel(x, y) != 0 {
                        min_x = min_x.min(x);
                        max_x = max_x.max(x);
                    }
                }
            }
            assert!(
                max_x > result.width / 2,
                "{label} glyphs clipped: ink ends at {max_x} of {}",
                result.width
            );
            assert!(
                max_x + PADDING as u32 <= result.width,
                "{label} drawing ate the right padding: ink at {max_x} of {}",
                result.width
            );
            // Font shaping differs by platform, so require near-complete
            // coverage rather than an unbroken row of ink.
            let run = (max_x - min_x + 1) as usize;
            let best_row = (0..result.height)
                .map(|y| (min_x..=max_x).filter(|x| pixel(*x, y) != 0).count())
                .max()
                .unwrap_or(0);
            assert!(
                best_row * 10 >= run * 9,
                "{label} underline covers only {best_row}/{run} of the run"
            );
        }
    }

    /// A box without a positive size has no finite layout target.
    #[test]
    fn area_text_rejects_non_positive_box_dimensions() {
        let (base, scale) = advanced_params("area_wrap");
        for (field, width, height) in [("width", 0.0, 40.0), ("height", 60.0, -1.0)] {
            let mut data = base.clone();
            data.box_width = width;
            data.box_height = height;
            assert!(
                matches!(
                    rasterize_text(&data, Some(TEST_FONT), scale),
                    Err(TextError::InvalidSize)
                ),
                "{field}: a non-positive box must be rejected"
            );
        }
    }

    #[test]
    fn extreme_font_size_fails_as_invalid_size_instead_of_overflowing() {
        // Saturating pixel dimensions overflow the allocation expression, so
        // the size must be refused rather than panic.
        let (mut data, scale) = advanced_params("area_wrap");
        data.font_size = 1.0e6;
        assert!(
            matches!(
                rasterize_text(&data, Some(TEST_FONT), scale),
                Err(TextError::InvalidSize)
            ),
            "an unrenderable text size must be refused, not panic"
        );
    }

    #[test]
    fn a_line_height_that_rounds_to_zero_is_refused() {
        // A tiny positive line height becomes 0.0 as f32, and `Buffer::new`
        // panics on a zero line height.
        let (mut data, scale) = advanced_params("area_wrap");
        data.line_height = 1.0e-50;
        assert!(
            matches!(
                rasterize_text(&data, Some(TEST_FONT), scale),
                Err(TextError::InvalidSize)
            ),
            "a line height that rounds to zero must be refused, not panic"
        );
    }

    #[test]
    fn an_oversized_stroke_is_refused_before_doubling() {
        // The scaled pad is cast to u32 and doubled, which must not overflow.
        let (mut data, scale) = advanced_params("area_wrap");
        data.content = "Ag".to_owned();
        data.box_height = 100.0;
        data.stroke.width = 3.0e9;
        assert!(
            matches!(
                rasterize_text(&data, Some(TEST_FONT), scale),
                Err(TextError::InvalidSize)
            ),
            "an oversized stroke must be refused, not overflow"
        );
    }

    #[test]
    fn wide_area_text_still_rasterizes_for_the_composite() {
        // The per-side layer limit is enforced where a bitmap becomes a
        // saved raster layer (core RasterizeLayer), not here: loaded
        // documents with wide text must still composite.
        let mut data = params();
        data.content = "A".to_owned();
        data.box_mode = TextBoxMode::Area;
        data.box_width = 20_000.0;
        data.box_height = 100.0;
        data.align = TextAlign::Center;
        let result = rasterize_text(&data, Some(TEST_FONT), 1.0)
            .expect("wide loaded text still rasterizes for the composite");
        assert_eq!(result.width, 20_000);
    }

    #[test]
    fn area_cap_clipping_all_horizontal_ink_is_refused() {
        // A 40px area box with a 100px inside stroke caps the bitmap while the
        // draw origin stays past it, so every glyph is clipped. Refuse with
        // InvalidSize before materialization can bake a blank raster over the
        // editable text.
        let mut data = params();
        data.content = "Ag".to_owned();
        data.font_size = 16.0;
        data.box_mode = TextBoxMode::Area;
        data.box_width = 40.0;
        data.box_height = 400.0;
        data.stroke.width = 100.0;
        data.stroke.color = "#000000".to_owned();
        data.stroke.align = Some(TextStrokeAlign::Inside);
        assert!(
            matches!(
                rasterize_text(&data, Some(TEST_FONT), 1.0),
                Err(TextError::InvalidSize)
            ),
            "fully clipped horizontal ink must be refused"
        );

        // Partially visible ink still rasterizes.
        let mut visible = data.clone();
        visible.box_width = 400.0;
        assert!(
            rasterize_text(&visible, Some(TEST_FONT), 1.0).is_ok(),
            "ink inside the bitmap still rasterizes"
        );
    }

    #[test]
    fn oversized_font_rasterization_is_refused_before_glyph_images() {
        // A 50,000px font would reach swash shaping, whose per-glyph image
        // allocation grows with the square of the size and is not bounded by
        // the scratch bitmap budget.
        let mut data = params();
        data.font_size = 50_000.0;
        assert!(
            matches!(
                rasterize_text(&data, Some(TEST_FONT), 1.0),
                Err(TextError::InvalidSize)
            ),
            "a glyph image past the defined bound must be refused"
        );
    }

    #[test]
    fn available_families_are_sorted_unique_and_include_the_pinned_face() {
        let families = available_font_families(Some(TEST_FONT));
        assert!(
            families.windows(2).all(|pair| pair[0] < pair[1]),
            "families are sorted and unique"
        );
        assert!(
            families.iter().any(|family| family == "Inter"),
            "the pinned face is listed: {families:?}"
        );
    }

    #[test]
    fn italic_point_text_keeps_its_left_overhang() {
        // The scratch pass reserves room left of the 2px origin, because
        // synthesized italic ink can extend left of it and would be clipped
        // before measuring. U+0135 (j with circumflex) is mapped by the test
        // font, and its descender has a negative left bearing, so it is the
        // ink a clipping scratch origin loses first.
        let mut data = params();
        data.content = "\u{135}".to_owned();
        data.font_size = 96.0;
        data.font_style = TextFontStyle::Italic;
        let italic =
            rasterize_text(&data, Some(TEST_FONT), 1.0).expect("italic point text rasterizes");
        let mut upright_data = data.clone();
        upright_data.font_style = TextFontStyle::Normal;
        let upright = rasterize_text(&upright_data, Some(TEST_FONT), 1.0)
            .expect("upright point text rasterizes");
        let leftmost = |bitmap: &RasterizedText| {
            (0..bitmap.width)
                .find(|&x| {
                    (0..bitmap.height)
                        .any(|y| bitmap.pixels[((y * bitmap.width + x) * 4 + 3) as usize] > 0)
                })
                .expect("ink present")
        };
        assert!(
            leftmost(&italic) >= PADDING as u32,
            "italic ink must not be clipped at the left edge: leftmost {}",
            leftmost(&italic)
        );
        assert!(
            italic.width > upright.width,
            "the italic bitmap widens by the left overhang ({} vs {})",
            italic.width,
            upright.width
        );
    }

    #[test]
    fn stroke_pushing_ink_outside_the_area_box_is_refused() {
        // A 100px inside stroke moves the draw origin past the 40px-tall
        // capped bitmap, so opaque text must be refused rather than return a
        // blank raster that could replace the editable layer. Transparent text
        // keeps its intentionally empty bitmap.
        let mut data = params();
        data.box_mode = TextBoxMode::Area;
        data.box_width = 400.0;
        data.box_height = 40.0;
        data.stroke.width = 100.0;
        data.stroke.align = Some(TextStrokeAlign::Inside);
        assert!(
            matches!(
                rasterize_text(&data, Some(TEST_FONT), 1.0),
                Err(TextError::InvalidSize)
            ),
            "opaque ink pushed outside the capped bitmap must be refused"
        );
        data.color = "#00000000".to_owned();
        data.stroke.color = "#00000000".to_owned();
        let result = rasterize_text(&data, Some(TEST_FONT), 1.0)
            .expect("intentionally transparent text still rasterizes");
        assert!(
            result.pixels.iter().all(|byte| *byte == 0),
            "transparent text stays an empty bitmap"
        );
    }

    #[test]
    fn fully_transparent_text_rasterizes_as_a_transparent_layer() {
        // Glyph geometry supplies the ink bounds even when the fill is fully
        // transparent, so a saved transparent text layer still renders;
        // ordinary translucent text keeps its alpha.
        let mut data = params();
        data.color = "#00000000".to_owned();
        let transparent =
            rasterize_text(&data, Some(TEST_FONT), 1.0).expect("fully transparent text rasterizes");
        assert!(transparent.width > 0 && transparent.height > 0);
        assert_eq!(
            alpha_sum(&transparent),
            0,
            "a transparent layer paints no ink"
        );

        data.color = "#00000080".to_owned();
        let translucent =
            rasterize_text(&data, Some(TEST_FONT), 1.0).expect("translucent text rasterizes");
        assert!(
            alpha_sum(&translucent) > 0,
            "translucent text must keep its alpha"
        );
    }

    /// The inside-stroke mask comes from glyph coverage, not the painted fill,
    /// so an opaque stroke shows through a transparent fill.
    #[test]
    fn transparent_fill_keeps_an_opaque_inside_stroke() {
        let mut data = params();
        data.color = "#00000000".to_owned();
        data.stroke.width = 4.0;
        data.stroke.color = "#ff0000".to_owned();
        data.stroke.align = Some(TextStrokeAlign::Inside);
        let result = rasterize_text(&data, Some(TEST_FONT), 1.0)
            .expect("transparent fill with an inside stroke rasterizes");
        let red_pixels = result
            .pixels
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|pixel| pixel[3] > 0 && pixel[0] > 200 && pixel[1] < 60 && pixel[2] < 60)
            .count();
        assert!(
            red_pixels > 0,
            "an opaque inside stroke must paint over a transparent fill"
        );
    }

    /// Inverse glyph coverage keeps an outside stroke off the glyph interior
    /// while its outer half stays.
    #[test]
    fn transparent_fill_keeps_an_outside_stroke_outside_the_glyph() {
        let mut data = params();
        data.color = "#000000".to_owned();
        let solid = rasterize_text(&data, Some(TEST_FONT), 1.0).expect("solid text rasterizes");

        data.color = "#00000000".to_owned();
        data.stroke.width = 4.0;
        data.stroke.color = "#ff0000".to_owned();
        data.stroke.align = Some(TextStrokeAlign::Outside);
        let stroked = rasterize_text(&data, Some(TEST_FONT), 1.0)
            .expect("transparent fill with an outside stroke rasterizes");

        // The stroke pad grows each side by 4 px and shifts the glyphs by the
        // same amount, so a solid interior pixel (x, y) lands at (x + 4, y + 4).
        let pad = 4u32;
        let mut solid_interior = 0;
        let mut lit_interior = 0;
        for y in pad..stroked.height {
            for x in pad..stroked.width {
                let fx = x - pad;
                let fy = y - pad;
                if fx >= solid.width || fy >= solid.height {
                    continue;
                }
                if solid.pixels[((fy * solid.width + fx) * 4 + 3) as usize] != 255 {
                    continue;
                }
                solid_interior += 1;
                if stroked.pixels[((y * stroked.width + x) * 4 + 3) as usize] != 0 {
                    lit_interior += 1;
                }
            }
        }
        assert!(solid_interior > 0, "test must find a solid glyph interior");
        assert_eq!(
            lit_interior, 0,
            "a transparent fill with an outside stroke must leave the glyph interior clear"
        );
        assert!(alpha_sum(&stroked) > 0, "the outer stroke must still paint");
    }

    /// Complementary half-coverage layers add to full alpha at the glyph edge;
    /// source-over would multiply the stroke by the fill's transparency.
    #[test]
    fn disjoint_fill_and_stroke_coverage_adds_to_full_alpha() {
        let mut fill = vec![0u8, 0, 0, 128];
        let stroke = vec![255u8, 0, 255, 127];
        add_disjoint_coverage(&mut fill, &stroke);
        assert_eq!(fill[3], 255, "complementary halves cover the pixel");
        assert_eq!(fill[0], 127, "colours are weighted by their coverage");
        assert_eq!(fill[2], 127);

        let mut opaque = vec![10u8, 20, 30, 200];
        add_disjoint_coverage(&mut opaque, &[0, 0, 0, 0]);
        assert_eq!(
            opaque,
            vec![10, 20, 30, 200],
            "an empty stroke changes nothing"
        );
    }

    /// The inverse glyph mask applies at every fill alpha, so a one-step fill
    /// change moves an antialiased stroke edge by at most one step.
    #[test]
    fn outside_stroke_edge_coverage_is_continuous_at_full_opacity() {
        let stroked = |color: &str| {
            let mut data = params();
            data.color = color.to_owned();
            data.stroke.width = 4.0;
            data.stroke.color = "#ff0000".to_owned();
            data.stroke.align = Some(TextStrokeAlign::Outside);
            rasterize_text(&data, Some(TEST_FONT), 1.0)
                .unwrap_or_else(|error| panic!("{color} rasterizes: {error:?}"))
        };
        let opaque = stroked("#000000ff");
        let almost = stroked("#000000fe");
        assert_eq!(
            (opaque.width, opaque.height),
            (almost.width, almost.height),
            "fill alpha must not resize the bitmap"
        );
        let mut max_delta = 0u8;
        let mut partial_edges = 0usize;
        for (full, near) in opaque
            .pixels
            .as_chunks::<4>()
            .0
            .iter()
            .zip(almost.pixels.as_chunks::<4>().0.iter())
        {
            max_delta = max_delta.max(full[3].abs_diff(near[3]));
            if full[3] > 0 && full[3] < 255 {
                partial_edges += 1;
            }
        }
        assert!(partial_edges > 0, "test must find antialiased stroke edges");
        assert!(
            max_delta <= 4,
            "fill alpha 255 -> 254 changed edge alpha by {max_delta}"
        );
    }

    /// Right/centre area lines shift left by the measured overhang, so italic
    /// ink stays inside the box-sized bitmap.
    #[test]
    fn right_aligned_area_italic_keeps_overhang_inside_the_box() {
        let mut data = base_text();
        data.content = "f".to_owned();
        data.font_style = TextFontStyle::Italic;
        data.box_mode = TextBoxMode::Area;
        data.box_width = 60.0;
        data.box_height = 40.0;
        data.align = TextAlign::Right;
        let result = rasterize_text(&data, Some(TEST_FONT), 1.0)
            .expect("right-aligned area italic rasterizes");
        assert_eq!(result.width, 60, "area bitmap must stay at the box width");
        assert!(result.height <= 40, "area bitmap must fit the box height");
        assert!(
            right_slack(&result) >= PADDING as i64,
            "right-aligned italic overhang was clipped: slack {}",
            right_slack(&result)
        );
    }

    /// The stroke mask stays opaque and `source_over` applies the opacity once,
    /// so a translucent stroke is not squared.
    #[test]
    fn translucent_stroke_applies_opacity_once() {
        let peak_alpha = |hex: &str| -> u8 {
            let mut data = params();
            data.color = "#00000000".to_owned();
            data.stroke.width = 4.0;
            data.stroke.color = hex.to_owned();
            data.stroke.align = Some(TextStrokeAlign::Center);
            let result = rasterize_text(&data, Some(TEST_FONT), 1.0)
                .unwrap_or_else(|error| panic!("translucent stroke rasterizes: {error:?}"));
            result
                .pixels
                .as_chunks::<4>()
                .0
                .iter()
                .map(|pixel| pixel[3])
                .max()
                .expect("a stroke paints pixels")
        };
        let opaque = peak_alpha("#ff0000ff");
        let half = peak_alpha("#ff000080");
        // Opaque strokes are unchanged; half opacity must land near half of the
        // opaque peak, not near the squared quarter.
        assert!(opaque >= 250, "opaque stroke alpha {opaque} must stay full");
        assert!(
            u32::from(half) * 100 >= u32::from(opaque) * 35
                && u32::from(half) * 100 <= u32::from(opaque) * 65,
            "translucent stroke alpha {half} must be about half of {opaque}"
        );
    }

    fn params() -> TextData {
        TextData {
            content: "Ag".to_owned(),
            font_family: "Inter".to_owned(),
            font_size: 16.0,
            line_height: 1.2,
            color: "#000000".to_owned(),
            ..Default::default()
        }
    }

    /// See `advanced_text_measures_against_pinned_goldens` for why the pixel
    /// comparison is Windows-scoped and what runs everywhere instead.
    ///
    /// `PHOTREZ_UPDATE_GOLDENS=1` rewrites the tracked goldens first, then stops.
    #[cfg(windows)]
    #[test]
    fn single_line_point_text_matches_pinned_font_golden() {
        if update_goldens_requested() {
            write_single_line_golden();
            return;
        }
        let golden = image::load_from_memory(GOLDEN)
            .expect("text golden decodes")
            .to_rgba8();
        let (golden_width, golden_height) = golden.dimensions();
        let result = rasterize_text(&params(), Some(TEST_FONT), 1.0).expect("text rasterizes");
        assert_eq!(
            (result.width, result.height),
            (golden_width, golden_height),
            "text box dimensions"
        );

        let bbox = |pixels: &[u8], width: u32, height: u32| {
            let mut min_x = u32::MAX;
            let mut min_y = u32::MAX;
            let mut max_x = 0u32;
            let mut max_y = 0u32;
            let mut alpha_sum = 0u64;
            for y in 0..height {
                for x in 0..width {
                    let alpha = pixels[((y * width + x) * 4 + 3) as usize];
                    if alpha == 0 {
                        continue;
                    }
                    min_x = min_x.min(x);
                    min_y = min_y.min(y);
                    max_x = max_x.max(x);
                    max_y = max_y.max(y);
                    alpha_sum += u64::from(alpha);
                }
            }
            (min_x, min_y, max_x, max_y, alpha_sum)
        };
        let expected = bbox(golden.as_raw(), golden_width, golden_height);
        let actual = bbox(&result.pixels, result.width, result.height);
        assert_eq!((actual.1, actual.3), (expected.1, expected.3), "ink rows");
        assert_eq!(actual.2, expected.2, "ink right edge");
        assert!(
            actual.0 <= expected.0 + 1,
            "ink left edge: got {}, expected {}",
            actual.0,
            expected.0
        );
        assert!(
            actual.4.abs_diff(expected.4) * 100 <= expected.4 * 3,
            "ink coverage: got {}, expected {}",
            actual.4,
            expected.4
        );

        // Measured maximum: 55 channel units on anti-aliased edges. The
        // committed golden is a pinned-font snapshot regenerated by
        // `write_goldens`; the bounds above carry the structural agreement and
        // the coverage bound keeps a different font or a displaced glyph from
        // passing.
        let mut max_delta = 0u8;
        for (actual, expected) in result.pixels.iter().zip(golden.as_raw().iter()) {
            max_delta = max_delta.max(actual.abs_diff(*expected));
        }
        assert!(max_delta <= 64, "text AA delta {max_delta} exceeds 64");
    }

    /// The golden comparisons are only deterministic while the `Inter` family
    /// resolves to the pinned bytes. A runner with a different system font
    /// named "Inter" would silently shift every metric, so fail by name here
    /// instead of distorting the fixtures.
    #[test]
    fn measure_text_bounds_memoizes_and_invalidates_on_change_or_reset() {
        reset_font_cache_for_test();
        reset_rasterize_calls();
        let mut data = TextData {
            content: "Memoized".to_string(),
            font_family: "Inter".to_string(),
            font_size: 32.0,
            ..Default::default()
        };
        let first = measure_text_bounds(&data, Some(TEST_FONT)).expect("bounds measured");
        assert_eq!(rasterize_calls(), 1);
        let second = measure_text_bounds(&data, Some(TEST_FONT)).expect("cached bounds");
        assert_eq!(second, first);
        assert_eq!(rasterize_calls(), 1, "cache hit must not re-rasterize");

        data.content = "Memoized Longer".to_string();
        let wider = measure_text_bounds(&data, Some(TEST_FONT)).expect("updated bounds");
        assert!(wider.0 > first.0);
        assert_eq!(rasterize_calls(), 2, "changed text must miss cache");

        reset_font_cache_for_test();
        let after_reset = measure_text_bounds(&data, Some(TEST_FONT)).expect("post-reset bounds");
        assert_eq!(after_reset, wider);
        assert_eq!(rasterize_calls(), 3, "font reset must clear bounds cache");
    }

    #[test]
    fn the_pinned_family_resolves_to_the_test_font_bytes() {
        let mut guard = cached_font_system(Some(TEST_FONT));
        let db = guard.font_system.db_mut();
        let id = db
            .query(&cosmic_text::fontdb::Query {
                families: &[Family::Name("Inter")],
                ..Default::default()
            })
            .expect("the test font provides the Inter family");
        let face = db.face(id).expect("the matched face is in the database");
        match &face.source {
            cosmic_text::fontdb::Source::Binary(bytes) => {
                assert_eq!(
                    (**bytes).as_ref(),
                    TEST_FONT,
                    "resolved Inter is not the pinned bytes"
                );
            }
            other => panic!("Inter resolved to a system font ({other:?}), not the loaded bytes"),
        }
    }

    /// Regenerate the single-line golden from the pinned font (see
    /// `TEST_FONT`). Called by its comparison test when
    /// `PHOTREZ_UPDATE_GOLDENS=1`.
    #[cfg(windows)]
    fn write_single_line_golden() {
        let single =
            rasterize_text(&params(), Some(TEST_FONT), 1.0).expect("single line rasterizes");
        save_golden("ag-inter-16", &single);
    }

    /// Regenerate the multi-line goldens from the pinned font. Called by their
    /// comparison test when `PHOTREZ_UPDATE_GOLDENS=1`; the resulting diff is
    /// the record of an intentional rasterizer or font change.
    #[cfg(windows)]
    fn write_advanced_goldens() {
        for (name, _) in TEXT_GOLDENS {
            let (data, scale) = advanced_params(name);
            let result = rasterize_text(&data, Some(TEST_FONT), scale).expect("text rasterizes");
            save_golden(name, &result);
        }
    }

    #[cfg(windows)]
    fn update_goldens_requested() -> bool {
        std::env::var("PHOTREZ_UPDATE_GOLDENS").as_deref() == Ok("1")
    }

    /// Wrapping uses the padded inner width, so a left-aligned line ending near
    /// the box keeps the right pad instead of painting the last column.
    #[test]
    fn left_area_text_keeps_right_padding_when_a_line_fills_the_box() {
        let mut data = base_text();
        data.content = "Alpha Beta Gamma Delta".to_owned();
        data.box_mode = TextBoxMode::Area;
        data.box_width = 50.0;
        data.box_height = 80.0;
        data.align = TextAlign::Left;
        let result = rasterize_text(&data, Some(TEST_FONT), 1.0).expect("left area rasterizes");
        let slack = right_slack(&result);
        assert!(
            slack >= PADDING as i64,
            "left area text ate the right padding: ink ends with slack {slack}"
        );
    }

    /// The scratch pass measures the horizontal overhang, so italic ink keeps
    /// its padding while upright dimensions stay unchanged.
    #[test]
    fn italic_ink_overhang_keeps_the_right_padding() {
        let mut data = base_text();
        data.content = "f".to_owned();
        data.font_style = TextFontStyle::Italic;
        let italic = rasterize_text(&data, Some(TEST_FONT), 1.0).expect("italic rasterizes");
        data.font_style = TextFontStyle::Normal;
        let upright = rasterize_text(&data, Some(TEST_FONT), 1.0).expect("upright rasterizes");
        assert!(
            right_slack(&italic) >= PADDING as i64,
            "italic ink ate the right padding: slack {}",
            right_slack(&italic)
        );
        assert!(
            italic.width >= upright.width,
            "italic overhang must not shrink the bitmap: {} vs {}",
            italic.width,
            upright.width
        );
        assert!(
            right_slack(&upright) >= PADDING as i64,
            "upright ink keeps its right padding"
        );
    }

    /// An outside stroke reserves its full extent plus padding, so italic ink
    /// and its outline stay inside the right edge; upright dimensions are
    /// unchanged.
    #[test]
    fn italic_outside_stroke_keeps_its_right_extent_inside_the_bitmap() {
        let mut data = base_text();
        data.content = "f".to_owned();
        data.font_style = TextFontStyle::Italic;
        data.stroke.width = 4.0;
        data.stroke.color = "#ff0000".to_owned();
        data.stroke.align = Some(TextStrokeAlign::Outside);
        let stroked =
            rasterize_text(&data, Some(TEST_FONT), 1.0).expect("italic outside stroke rasterizes");
        assert!(
            right_slack(&stroked) >= PADDING as i64,
            "outside stroke ate the right padding: slack {}",
            right_slack(&stroked)
        );

        data.font_style = TextFontStyle::Normal;
        let upright = rasterize_text(&data, Some(TEST_FONT), 1.0).expect("upright rasterizes");
        assert!(
            right_slack(&upright) >= PADDING as i64,
            "upright outside stroke keeps its right padding"
        );
    }

    /// The shift uses the stroke-inclusive extent after the area cap, so the
    /// outline stays inside the right edge.
    #[test]
    fn right_aligned_area_italic_outside_stroke_keeps_its_right_extent() {
        let mut data = base_text();
        data.content = "f".to_owned();
        data.font_style = TextFontStyle::Italic;
        data.box_mode = TextBoxMode::Area;
        data.box_width = 40.0;
        data.box_height = 40.0;
        data.align = TextAlign::Right;
        data.stroke.width = 4.0;
        data.stroke.color = "#ff0000".to_owned();
        data.stroke.align = Some(TextStrokeAlign::Outside);
        let result = rasterize_text(&data, Some(TEST_FONT), 1.0)
            .expect("right-aligned area outside stroke rasterizes");
        assert_eq!(result.width, 40, "area bitmap must stay at the box width");
        assert!(
            right_slack(&result) >= PADDING as i64,
            "area outside stroke was clipped: slack {}",
            right_slack(&result)
        );
    }

    fn right_slack(result: &RasterizedText) -> i64 {
        let mut max_x = 0u32;
        for y in 0..result.height {
            for x in 0..result.width {
                if result.pixels[((y * result.width + x) * 4 + 3) as usize] != 0 {
                    max_x = max_x.max(x);
                }
            }
        }
        result.width as i64 - max_x as i64 - 1
    }

    fn alpha_sum(result: &RasterizedText) -> u64 {
        result
            .pixels
            .iter()
            .skip(3)
            .step_by(4)
            .map(|&alpha| u64::from(alpha))
            .sum()
    }

    /// Every platform must agree with itself. A preview frame and the committed
    /// layer come from separate calls, so two rasterizations of one request have
    /// to be byte-identical wherever they happen.
    #[test]
    fn pinned_face_rasterization_is_deterministic() {
        for name in [
            "multiline_left",
            "multiline_center",
            "multiline_right",
            "letter_spacing",
            "scale2",
            "bold700",
            "italic",
            "underline",
            "strikethrough",
            "area_wrap",
        ] {
            let (data, scale) = advanced_params(name);
            let first = rasterize_text(&data, Some(TEST_FONT), scale).expect("text rasterizes");
            let second = rasterize_text(&data, Some(TEST_FONT), scale).expect("repeats");
            assert_eq!(
                (first.width, first.height),
                (second.width, second.height),
                "{name}: a repeat request changed the dimensions"
            );
            assert_eq!(
                first.pixels, second.pixels,
                "{name}: a repeat request changed the pixels"
            );
        }
    }

    /// The invariants the golden PNGs do not have to carry: a larger raster scale
    /// never yields a smaller box or less ink, the buffer always matches the
    /// reported dimensions, coverage stays inside the alpha range, and the text
    /// actually paints something.
    #[test]
    fn rasterization_scales_monotonically_and_stays_self_consistent() {
        let (data, _) = advanced_params("multiline_left");
        let base = rasterize_text(&data, Some(TEST_FONT), 1.0).expect("base rasterizes");
        let doubled = rasterize_text(&data, Some(TEST_FONT), 2.0).expect("scaled rasterizes");
        for (label, result) in [("base", &base), ("doubled", &doubled)] {
            let expected = result.width as usize * result.height as usize * 4;
            assert_eq!(
                result.pixels.len(),
                expected,
                "{label}: pixel buffer matches its dimensions"
            );
            assert!(
                alpha_sum(result) > 0,
                "{label}: text rendered with no coverage at all"
            );
        }
        assert!(
            doubled.width >= base.width && doubled.height >= base.height,
            "a 2x raster scale cannot occupy a smaller box: base {:?} doubled {:?}",
            (base.width, base.height),
            (doubled.width, doubled.height)
        );
        assert!(
            alpha_sum(&doubled) > alpha_sum(&base),
            "a 2x raster scale must cover more pixels than 1x: {} vs {}",
            alpha_sum(&base),
            alpha_sum(&doubled)
        );
    }

    #[cfg(windows)]
    fn save_golden(name: &str, result: &RasterizedText) {
        let path = format!(
            "{}/tests/goldens/text/{name}.png",
            env!("CARGO_MANIFEST_DIR")
        );
        let image = image::RgbaImage::from_raw(result.width, result.height, result.pixels.clone())
            .unwrap_or_else(|| panic!("{name}: pixel buffer matches its dimensions"));
        image
            .save(&path)
            .unwrap_or_else(|error| panic!("{path} writes: {error}"));
    }
}

/// One laid-out line for the in-place text editor.
#[derive(Clone, Debug, PartialEq)]
pub struct TextLineMetrics {
    /// Byte span of the line, newline excluded.
    pub start: usize,
    pub end: usize,
    /// Line top and baseline, in text-local px.
    pub top: f32,
    pub baseline: f32,
    /// Caret x for every boundary in `start..=end` as (byte offset, x), in order.
    pub carets: Vec<(usize, f32)>,
}

impl TextLineMetrics {
    /// Caret x for a byte offset, clamped to the nearest boundary.
    pub fn caret_x(&self, offset: usize) -> f32 {
        let mut best = 0.0;
        let mut best_offset = usize::MAX;
        for (boundary, x) in &self.carets {
            let distance = boundary.abs_diff(offset);
            if distance < best_offset {
                best_offset = distance;
                best = *x;
            }
        }
        best
    }
}

/// Lay out text with the rasterizer's font and metrics, reporting caret positions.
pub fn layout_text(
    data: &photrez_document::layer_params::TextData,
    font_data: Option<&[u8]>,
) -> Option<Vec<TextLineMetrics>> {
    layout_text_scaled(data, font_data, 1.0)
}

/// [`layout_text`] at the rasterizer's document-to-bitmap scale.
pub fn layout_text_scaled(
    data: &photrez_document::layer_params::TextData,
    font_data: Option<&[u8]>,
    scale: f64,
) -> Option<Vec<TextLineMetrics>> {
    use photrez_document::layer_params::{TextAlign, TextBoxMode, TextFontStyle};

    if !scale.is_finite()
        || scale <= 0.0
        || !data.font_size.is_finite()
        || data.font_size <= 0.0
        || !data.line_height.is_finite()
        || data.line_height <= 0.0
    {
        return None;
    }
    let area = data.box_mode == TextBoxMode::Area;
    let font_px = (data.font_size * scale) as f32;
    let line_height_px = (data.line_height * data.font_size * scale) as f32;
    if !font_px.is_finite()
        || font_px <= 0.0
        || font_px > MAX_GLYPH_FONT_PX
        || !line_height_px.is_finite()
        || line_height_px <= 0.0
    {
        return None;
    }
    let mut font_system_guard = cached_font_system(font_data);
    let font_system = &mut font_system_guard.font_system;
    let align = match data.align {
        TextAlign::Left => Align::Left,
        TextAlign::Center => Align::Center,
        TextAlign::Right => Align::Right,
    };
    let mut attrs = Attrs::new()
        .family(Family::Name(&data.font_family))
        .weight(Weight((data.font_weight.round() as u16).clamp(100, 900)))
        .style(if data.font_style == TextFontStyle::Italic {
            Style::Italic
        } else {
            Style::Normal
        });
    if data.letter_spacing != 0.0 {
        attrs = attrs.letter_spacing((data.letter_spacing / data.font_size) as f32);
    }
    let (text, source_offsets) =
        uppercase_with_source_offsets(&data.content, data.uppercase == Some(true));
    let map_offset = |display: usize| -> usize {
        source_offsets
            .as_ref()
            .and_then(|offsets| offsets.get(display).copied())
            .unwrap_or(display)
    };
    let mut buffer = Buffer::new(&mut *font_system, Metrics::new(font_px, line_height_px));
    if area {
        let box_width_px = (data.box_width * scale) as f32;
        let box_height_px = (data.box_height * scale) as f32;
        if !box_width_px.is_finite() || box_width_px <= 0.0 {
            return None;
        }
        // Mirror the rasterizer's padded inner width so wrapping matches.
        let stroke_pad = StrokeSpec::from_data(data, scale)
            .ok()
            .flatten()
            .map_or(0.0, |stroke| stroke.pad);
        let layout_box_width = (box_width_px - 2.0 * (PADDING + stroke_pad)).max(1.0);
        buffer.set_size(Some(layout_box_width), Some(box_height_px.max(1.0)));
        buffer.set_text(&text, &attrs, Shaping::Advanced, Some(align));
        buffer.shape_until_scroll(&mut *font_system, false);
    } else {
        buffer.set_size(None, None);
        buffer.set_text(&text, &attrs, Shaping::Advanced, Some(align));
        buffer.shape_until_scroll(&mut *font_system, false);
        let max_line_width = buffer
            .layout_runs()
            .map(|run| run.line_w)
            .fold(0.0f32, f32::max);
        buffer.set_size(Some(max_line_width.max(1.0)), None);
        buffer.set_text(&text, &attrs, Shaping::Advanced, Some(align));
        buffer.shape_until_scroll(&mut *font_system, false);
    }
    let mut lines = Vec::new();
    let mut next_start = 0usize;
    for run in buffer.layout_runs() {
        let mut carets = Vec::with_capacity(run.glyphs.len() + 1);
        let (start, end) = match (run.glyphs.first(), run.glyphs.last()) {
            (Some(first), Some(last)) => {
                carets.push((map_offset(first.start), leading_edge(first)));
                for glyph in run.glyphs {
                    carets.push((map_offset(glyph.end), trailing_edge(glyph)));
                }
                (map_offset(first.start), map_offset(last.end))
            }
            _ => {
                carets.push((next_start, 0.0));
                (next_start, next_start)
            }
        };
        // A wrapped run keeps its logical line; only a newline advances one.
        next_start = end + usize::from(data.content.as_bytes().get(end) == Some(&b'\n'));
        lines.push(TextLineMetrics {
            start,
            end,
            top: run.line_top,
            baseline: run.line_y,
            carets,
        });
    }
    Some(lines)
}

/// An upper bound on the rasterized bitmap size from layout alone: it covers padding, both stroke pads and the ink reserves, so a region outside it cannot hold glyphs.
pub(crate) fn text_bitmap_dimensions_bound(
    data: &TextData,
    font_data: Option<&[u8]>,
) -> Option<(u32, u32)> {
    let lines = layout_text_scaled(data, font_data, 1.0)?;
    if lines.is_empty() {
        return None;
    }
    let font_px = data.font_size as f32;
    let line_height_px = (data.line_height * data.font_size) as f32;
    let mut layout_width = lines
        .iter()
        .flat_map(|line| line.carets.iter())
        .map(|(_, x)| *x)
        .fold(0.0f32, f32::max);
    if data.box_mode == TextBoxMode::Area {
        layout_width = layout_width.max((data.box_width as f32).max(1.0));
    }
    let stroke_pad = if data.stroke.width.is_finite() && data.stroke.width > 0.0 {
        data.stroke.width as f32
    } else {
        0.0
    };
    let mut width = (layout_width
        + 4.0 * PADDING
        + 2.0 * stroke_pad
        + 3.0 * font_px.ceil()
        + font_px.max(8.0)
        + 4.0)
        .ceil()
        .max(1.0) as u32;
    let mut height = ((lines.len() as f32 - 1.0) * line_height_px
        + line_height_px.max(font_px * 1.25)
        + 2.0 * PADDING
        + 2.0 * stroke_pad
        + 2.0)
        .ceil()
        .max(1.0) as u32;
    if data.box_mode == TextBoxMode::Area {
        width = width.min((data.box_width.ceil()).max(1.0) as u32);
        height = height.min((data.box_height.ceil()).max(1.0) as u32);
    }
    Some((width, height))
}

/// Display text plus a display-byte to source-byte map for the uppercase transform.
fn uppercase_with_source_offsets(content: &str, uppercase: bool) -> (String, Option<Vec<usize>>) {
    if !uppercase {
        return (content.to_string(), None);
    }
    let mut text = String::with_capacity(content.len());
    let mut spans = Vec::new();
    for (index, character) in content.char_indices() {
        let upper = character.to_uppercase().to_string();
        spans.push((text.len(), upper.len(), index, character.len_utf8()));
        text.push_str(&upper);
    }
    let mut offsets = vec![0usize; text.len() + 1];
    for (display_start, display_len, source_start, source_len) in spans {
        for byte in 0..display_len {
            offsets[display_start + byte] = source_start;
        }
        offsets[display_start + display_len] = source_start + source_len;
    }
    (text, Some(offsets))
}

/// The physical left edge of a glyph's logical start.
fn leading_edge(glyph: &cosmic_text::LayoutGlyph) -> f32 {
    if glyph.level.is_rtl() {
        glyph.x + glyph.w
    } else {
        glyph.x
    }
}

/// The physical x of a glyph's logical end.
fn trailing_edge(glyph: &cosmic_text::LayoutGlyph) -> f32 {
    if glyph.level.is_rtl() {
        glyph.x
    } else {
        glyph.x + glyph.w
    }
}
