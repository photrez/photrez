use std::io::Cursor;

// PNG decode offload.
// Bench (2026-08-21): the image-crate path decodes a 4K PNG in 145ms.
// Decode-into-pinned-buffer shape: the file
// bytes cross the host boundary once; decoded RGBA stays in memory for
// zero-copy readout. Two-step (dimensions first) lets the caller apply its own
// max-dimension guard BEFORE allocating pixel memory.

/// Header-only dimension probe via PNG signature and IHDR CRC; performs no decompression.
pub fn png_dimensions(png_bytes: &[u8]) -> Result<DecodedImageMeta, String> {
    let (width, height) = png_ihdr_dimensions(png_bytes)
        .ok_or_else(|| "PNG header parse failed: invalid PNG header".to_string())?;
    Ok(DecodedImageMeta { width, height })
}

pub struct DecodedImageMeta {
    width: u32,
    height: u32,
}

impl DecodedImageMeta {
    pub fn width(&self) -> u32 {
        self.width
    }
    pub fn height(&self) -> u32 {
        self.height
    }
}

fn png_ihdr_dimensions(png_bytes: &[u8]) -> Option<(u32, u32)> {
    if png_bytes.get(..8)? != b"\x89PNG\r\n\x1a\n" {
        return None;
    }
    let ihdr = png_bytes.get(8..33)?;
    if u32::from_be_bytes(ihdr[0..4].try_into().ok()?) != 13 || &ihdr[4..8] != b"IHDR" {
        return None;
    }

    let chunk_crc = png_bytes.get(12..29)?.iter().fold(!0u32, |mut crc, byte| {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xedb8_8320 & 0u32.wrapping_sub(crc & 1));
        }
        crc
    }) ^ !0u32;
    if u32::from_be_bytes(ihdr[21..25].try_into().ok()?) != chunk_crc {
        return None;
    }

    let width = u32::from_be_bytes(ihdr[8..12].try_into().ok()?);
    let height = u32::from_be_bytes(ihdr[12..16].try_into().ok()?);
    (width != 0 && height != 0).then_some((width, height))
}

fn png_decode_max_alloc(dst_len: usize, png_len: usize) -> Result<u64, String> {
    // Allow 4x input bytes for png 0.18 text-chunk double-accounting while bounding bombs.
    let chunk_headroom = png_len
        .checked_mul(4)
        .ok_or_else(|| "PNG decode allocation limit too large".to_string())?;
    let budget = dst_len
        .checked_add(chunk_headroom)
        .ok_or_else(|| "PNG decode allocation limit too large".to_string())?;
    u64::try_from(budget).map_err(|_| "PNG decode allocation limit too large".to_string())
}

/// Full bounded decode of `png_bytes` into `dst` (must be >= width*height*4).
pub fn decode_png_into(png_bytes: &[u8], dst: &mut [u8]) -> Result<DecodedImageMeta, String> {
    let (ihdr_width, ihdr_height) = png_ihdr_dimensions(png_bytes)
        .ok_or_else(|| "PNG decode failed: invalid PNG header".to_string())?;
    let need = (ihdr_width as usize)
        .checked_mul(ihdr_height as usize)
        .and_then(|pixels| pixels.checked_mul(4))
        .ok_or_else(|| "PNG dimensions too large".to_string())?;
    if dst.len() < need {
        return Err(format!("buffer too small: {} < {}", dst.len(), need));
    }

    let destination_limit =
        u64::try_from(dst.len()).map_err(|_| "destination buffer too large".to_string())?;
    let max_alloc = png_decode_max_alloc(dst.len(), png_bytes.len())?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(ihdr_width);
    limits.max_image_height = Some(ihdr_height);
    limits.max_alloc = Some(max_alloc);

    let mut reader =
        image::ImageReader::with_format(Cursor::new(png_bytes), image::ImageFormat::Png);
    reader.limits(limits);
    let decoder = reader
        .into_decoder()
        .map_err(|e| format!("PNG decode failed: {}", e))?;
    let decoded_bytes = image::ImageDecoder::total_bytes(&decoder);
    // Allow up to 16-bit RGBA native decode before `to_rgba8()` converts to 4 bytes/px.
    let native_limit = destination_limit.saturating_mul(2);
    if decoded_bytes > native_limit {
        return Err(format!(
            "PNG decoded allocation too large: {} > {}",
            decoded_bytes, native_limit
        ));
    }

    let img = image::DynamicImage::from_decoder(decoder)
        .map_err(|e| format!("PNG decode failed: {}", e))?;
    let rgba = img.to_rgba8();
    let (width, height) = rgba.dimensions();
    let pixels = rgba.as_raw();
    let need = pixels.len();
    if dst.len() < need {
        return Err(format!("buffer too small: {} < {}", dst.len(), need));
    }
    dst[..need].copy_from_slice(pixels);
    Ok(DecodedImageMeta { width, height })
}

/// Header-only, post-EXIF dimensions: no pixel memory; callers size from this.
pub fn image_dimensions(
    image_bytes: &[u8],
    format: image::ImageFormat,
) -> Result<DecodedImageMeta, String> {
    let ((width, height), orientation) = probe_dimensions(image_bytes, format)?;
    let (width, height) = oriented_dimensions(width, height, orientation);
    Ok(DecodedImageMeta { width, height })
}

/// The stored (pre-EXIF) dimensions plus the EXIF orientation of one image.
fn probe_dimensions(
    image_bytes: &[u8],
    format: image::ImageFormat,
) -> Result<((u32, u32), image::metadata::Orientation), String> {
    use image::ImageDecoder as _;
    use image::metadata::Orientation;

    if !is_supported_image_format(format) {
        return Err(format!("Unsupported image format: {format:?}"));
    }
    if format == image::ImageFormat::Png {
        let dimensions = png_ihdr_dimensions(image_bytes)
            .ok_or_else(|| "Image dimensions probe failed: invalid PNG header".to_string())?;
        return Ok((dimensions, Orientation::NoTransforms));
    }
    let mut probe = image::ImageReader::with_format(Cursor::new(image_bytes), format);
    probe.no_limits();
    let mut decoder = probe
        .into_decoder()
        .map_err(|e| format!("Image dimensions probe failed: {e}"))?;
    // The WebP metadata reader allocates a declared length: validate chunk extents.
    let orientation =
        if format == image::ImageFormat::WebP && !webp_declared_chunks_fit(image_bytes) {
            Orientation::NoTransforms
        } else {
            decoder.orientation().unwrap_or(Orientation::NoTransforms)
        };
    Ok((decoder.dimensions(), orientation))
}

/// Whether every declared WebP RIFF chunk fits inside `bytes`.
fn webp_declared_chunks_fit(bytes: &[u8]) -> bool {
    let Some(header) = bytes.get(..12) else {
        return false;
    };
    if &header[..4] != b"RIFF" || &header[8..12] != b"WEBP" {
        return false;
    }
    let mut offset = 12usize;
    while offset < bytes.len() {
        let Some(chunk) = bytes.get(offset..offset + 8) else {
            return false;
        };
        let declared = u32::from_le_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]) as usize;
        let padded = declared.saturating_add(declared & 1);
        let Some(end) = offset
            .checked_add(8)
            .and_then(|start| start.checked_add(padded))
        else {
            return false;
        };
        if end > bytes.len() {
            return false;
        }
        offset = end;
    }
    offset == bytes.len()
}

/// EXIF orientation turns the stored raster: 90 and 270 degrees swap the axes.
fn oriented_dimensions(
    width: u32,
    height: u32,
    orientation: image::metadata::Orientation,
) -> (u32, u32) {
    use image::metadata::Orientation;

    match orientation {
        Orientation::Rotate90
        | Orientation::Rotate270
        | Orientation::Rotate90FlipH
        | Orientation::Rotate270FlipH => (height, width),
        _ => (width, height),
    }
}

fn is_supported_image_format(format: image::ImageFormat) -> bool {
    matches!(
        format,
        image::ImageFormat::Png
            | image::ImageFormat::Jpeg
            | image::ImageFormat::WebP
            | image::ImageFormat::Gif
            | image::ImageFormat::Bmp
            | image::ImageFormat::Tiff
    )
}

/// Core pixel decode primitive; this does not provide production import coverage.
pub fn decode_image_into(
    image_bytes: &[u8],
    format: image::ImageFormat,
    dst: &mut [u8],
) -> Result<DecodedImageMeta, String> {
    let ((raw_width, raw_height), orientation) = probe_dimensions(image_bytes, format)?;
    let (width, height) = oriented_dimensions(raw_width, raw_height, orientation);
    let needed = (width as usize)
        .checked_mul(height as usize)
        .and_then(|pixels| pixels.checked_mul(4))
        .ok_or_else(|| "Image dimensions too large".to_string())?;
    if dst.len() < needed {
        return Err(format!("buffer too small: {} < {}", dst.len(), needed));
    }

    let destination_limit =
        u64::try_from(dst.len()).map_err(|_| "destination buffer too large".to_string())?;
    let allocation_budget = dst
        .len()
        .checked_add(image_bytes.len())
        .ok_or_else(|| "decode allocation limit too large".to_string())?;
    let max_alloc = u64::try_from(allocation_budget)
        .map_err(|_| "decode allocation limit too large".to_string())?;
    let mut limits = image::Limits::default();
    // The decoder sees the stored raster; post-EXIF limits would reject a rotated portrait.
    limits.max_image_width = Some(raw_width);
    limits.max_image_height = Some(raw_height);
    limits.max_alloc = Some(max_alloc);

    let mut reader = image::ImageReader::with_format(Cursor::new(image_bytes), format);
    reader.limits(limits);
    let decoder = reader
        .into_decoder()
        .map_err(|e| format!("Image decoder setup failed: {e}"))?;
    let decoded_bytes = image::ImageDecoder::total_bytes(&decoder);
    if decoded_bytes > destination_limit {
        return Err(format!(
            "decoded image allocation too large: {decoded_bytes} > {destination_limit}"
        ));
    }

    let mut decoded = image::DynamicImage::from_decoder(decoder)
        .map_err(|e| format!("Image decode failed: {e}"))?;
    decoded.apply_orientation(orientation);
    let rgba = decoded.to_rgba8();
    let pixels = rgba.as_raw();
    if dst.len() < pixels.len() {
        return Err(format!(
            "buffer too small: {} < {}",
            dst.len(),
            pixels.len()
        ));
    }
    dst[..pixels.len()].copy_from_slice(pixels);
    Ok(DecodedImageMeta {
        width: rgba.width(),
        height: rgba.height(),
    })
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum ExportFormat {
    Png,
    Jpeg,
    WebP,
    Tiff,
}

/// Encode a pre-composited RGBA buffer to a file format. The caller composites
/// layers and passes the final RGBA bytes here. Kept free
/// of any `Document`/layer model so the core crate carries no inert state code.
pub fn encode_image(
    width: u32,
    height: u32,
    rgba_bytes: &[u8],
    format_str: &str,
    quality: u8,
) -> Result<Vec<u8>, String> {
    encode_image_inner(width, height, rgba_bytes, format_str, quality)
}

fn encode_image_inner(
    width: u32,
    height: u32,
    rgba_bytes: &[u8],
    format_str: &str,
    quality: u8,
) -> Result<Vec<u8>, String> {
    if rgba_bytes.len() != (width as usize * height as usize * 4) {
        return Err("Invalid pixel buffer length for width and height".to_string());
    }

    let format = match format_str.to_lowercase().as_str() {
        "png" => ExportFormat::Png,
        "jpeg" | "jpg" => ExportFormat::Jpeg,
        "webp" => ExportFormat::WebP,
        "tiff" => ExportFormat::Tiff,
        _ => return Err("Unsupported export format".to_string()),
    };

    let mut pixels = rgba_bytes.to_vec();

    // Composite JPEGs on white solid background if background is transparent
    if let ExportFormat::Jpeg = format {
        for i in (0..pixels.len()).step_by(4) {
            let r = pixels[i] as f32 / 255.0;
            let g = pixels[i + 1] as f32 / 255.0;
            let b = pixels[i + 2] as f32 / 255.0;
            let a = pixels[i + 3] as f32 / 255.0;

            let out_r = r * a + 1.0 * (1.0 - a);
            let out_g = g * a + 1.0 * (1.0 - a);
            let out_b = b * a + 1.0 * (1.0 - a);

            pixels[i] = (out_r * 255.0).round().min(255.0) as u8;
            pixels[i + 1] = (out_g * 255.0).round().min(255.0) as u8;
            pixels[i + 2] = (out_b * 255.0).round().min(255.0) as u8;
            pixels[i + 3] = 255;
        }
    }

    let mut encoded_bytes = Vec::new();

    let img_buffer = image::ImageBuffer::<image::Rgba<u8>, _>::from_raw(width, height, pixels)
        .ok_or_else(|| "Failed to create ImageBuffer from pixel vector".to_string())?;

    match format {
        ExportFormat::Png => {
            img_buffer
                .write_to(
                    &mut Cursor::new(&mut encoded_bytes),
                    image::ImageFormat::Png,
                )
                .map_err(|e| format!("Failed to encode PNG: {}", e))?;
        }
        ExportFormat::Jpeg => {
            let rgb_buffer = image::ImageBuffer::<image::Rgb<u8>, _>::from_raw(
                width,
                height,
                img_buffer
                    .pixels()
                    .flat_map(|p| [p[0], p[1], p[2]])
                    .collect::<Vec<u8>>(),
            )
            .ok_or_else(|| "Failed to create RGB buffer".to_string())?;

            let clamped_quality = quality.clamp(1, 100);
            let mut cursor = Cursor::new(&mut encoded_bytes);
            let mut encoder =
                image::codecs::jpeg::JpegEncoder::new_with_quality(&mut cursor, clamped_quality);
            encoder
                .encode_image(&rgb_buffer)
                .map_err(|e| format!("Failed to encode JPEG: {}", e))?;
        }
        ExportFormat::WebP => {
            // NOTE: the `image` crate's WebP support (image-webp 0.2.4) is
            // LOSSLESS-ONLY — it ignores `quality` and always writes a VP8L
            // (lossless) file. That is CORRECT (exact round-trip, no data loss),
            // but produces large files and does not honor the quality slider:
            // this is the only WebP path this build ships, so WebP export is
            // always lossless. See FEATURES.md WebP note (the earlier "~5 KB
            // defect" was a compressible test-fixture artifact, not data loss).
            img_buffer
                .write_to(
                    &mut Cursor::new(&mut encoded_bytes),
                    image::ImageFormat::WebP,
                )
                .map_err(|e| format!("Failed to encode WebP: {}", e))?;
        }
        ExportFormat::Tiff => {
            // TIFF is lossless and preserves alpha; quality is ignored.
            img_buffer
                .write_to(
                    &mut Cursor::new(&mut encoded_bytes),
                    image::ImageFormat::Tiff,
                )
                .map_err(|e| format!("Failed to encode TIFF: {}", e))?;
        }
    }

    Ok(encoded_bytes)
}

pub fn encode_grayscale_png(width: u32, height: u32, gray_bytes: &[u8]) -> Result<Vec<u8>, String> {
    let expected = (width as usize)
        .checked_mul(height as usize)
        .ok_or_else(|| "Mask PNG dimensions overflow".to_string())?;
    if gray_bytes.len() != expected {
        return Err("Invalid grayscale buffer length for width and height".to_string());
    }
    let img_buffer =
        image::ImageBuffer::<image::Luma<u8>, _>::from_raw(width, height, gray_bytes.to_vec())
            .ok_or_else(|| "Failed to create grayscale ImageBuffer".to_string())?;
    let mut encoded = Vec::new();
    img_buffer
        .write_to(&mut Cursor::new(&mut encoded), image::ImageFormat::Png)
        .map_err(|error| format!("Failed to encode grayscale PNG: {error}"))?;
    Ok(encoded)
}

pub fn decode_grayscale_png_into(
    png_bytes: &[u8],
    dst: &mut [u8],
) -> Result<DecodedImageMeta, String> {
    let (ihdr_width, ihdr_height) = png_ihdr_dimensions(png_bytes)
        .ok_or_else(|| "PNG decode failed: invalid PNG header".to_string())?;
    let need = (ihdr_width as usize)
        .checked_mul(ihdr_height as usize)
        .ok_or_else(|| "PNG dimensions too large".to_string())?;
    if dst.len() < need {
        return Err(format!("buffer too small: {} < {}", dst.len(), need));
    }
    let rgba_budget = need
        .checked_mul(4)
        .ok_or_else(|| "PNG decode allocation limit too large".to_string())?;
    let destination_limit =
        u64::try_from(rgba_budget).map_err(|_| "destination buffer too large".to_string())?;
    let max_alloc = png_decode_max_alloc(rgba_budget, png_bytes.len())?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(ihdr_width);
    limits.max_image_height = Some(ihdr_height);
    limits.max_alloc = Some(max_alloc);

    let mut reader =
        image::ImageReader::with_format(Cursor::new(png_bytes), image::ImageFormat::Png);
    reader.limits(limits);
    let decoder = reader
        .into_decoder()
        .map_err(|error| format!("PNG decode failed: {error}"))?;
    let decoded_bytes = image::ImageDecoder::total_bytes(&decoder);
    let native_limit = destination_limit.saturating_mul(2);
    if decoded_bytes > native_limit {
        return Err(format!(
            "PNG decoded allocation too large: {decoded_bytes} > {native_limit}"
        ));
    }
    let img = image::DynamicImage::from_decoder(decoder)
        .map_err(|error| format!("PNG decode failed: {error}"))?;
    let luma = img.to_luma8();
    let (width, height) = luma.dimensions();
    let pixels = luma.as_raw();
    if dst.len() < pixels.len() {
        return Err(format!(
            "buffer too small: {} < {}",
            dst.len(),
            pixels.len()
        ));
    }
    dst[..pixels.len()].copy_from_slice(pixels);
    Ok(DecodedImageMeta { width, height })
}

#[cfg(test)]
mod tests;
