//! Paint the tool icon cursors from the embedded `tool_cursors.curres` bitmaps.

use std::sync::{Arc, OnceLock};

use gpui_kit::{Bounds, Corners, Pixels, RenderImage, Window, point, px, size};

const RECORD_LEN: usize = 16_940;
const BITMAP_SIZE: usize = 64;
const TOOL_COUNT: usize = crate::app::cursor::BITMAP_TOOL_COUNT;
const RESOURCE: &[u8] = include_bytes!("../../../assets/cursors/tool_cursors.curres");

fn decode_tool_bgra(index: usize) -> Vec<u8> {
    let record = &RESOURCE[index * RECORD_LEN..(index + 1) * RECORD_LEN];
    let dib = &record[4..];
    let row_stride = BITMAP_SIZE * 4;
    let bits = &dib[40..];
    let mut bgra = vec![0u8; BITMAP_SIZE * BITMAP_SIZE * 4];
    for row in 0..BITMAP_SIZE {
        let src_start = (BITMAP_SIZE - 1 - row) * row_stride;
        let dst_start = row * row_stride;
        bgra[dst_start..dst_start + row_stride]
            .copy_from_slice(&bits[src_start..src_start + row_stride]);
    }
    bgra
}

fn tool_image(index: usize) -> Arc<RenderImage> {
    static CACHE: [OnceLock<Arc<RenderImage>>; TOOL_COUNT] = [
        OnceLock::new(),
        OnceLock::new(),
        OnceLock::new(),
        OnceLock::new(),
        OnceLock::new(),
        OnceLock::new(),
        OnceLock::new(),
    ];
    CACHE[index]
        .get_or_init(|| {
            let bgra = decode_tool_bgra(index);
            let Some(buffer) =
                ::image::ImageBuffer::from_raw(BITMAP_SIZE as u32, BITMAP_SIZE as u32, bgra)
            else {
                unreachable!("tool cursor bitmap is 64x64");
            };
            Arc::new(RenderImage::new(vec![::image::Frame::new(buffer)]))
        })
        .clone()
}

fn hotspot_for(index: u8) -> (f32, f32) {
    let idx = usize::from(index).min(TOOL_COUNT - 1);
    let record = &RESOURCE[idx * RECORD_LEN..(idx + 1) * RECORD_LEN];
    let x = u16::from_le_bytes([record[0], record[1]]);
    let y = u16::from_le_bytes([record[2], record[3]]);
    (f32::from(x) / 2.0, f32::from(y) / 2.0)
}

fn tool_cursor_bounds(position: (f32, f32), index: u8, sprite_size: f32) -> Bounds<Pixels> {
    let (hx, hy) = hotspot_for(index);
    let scale = sprite_size / 32.0;
    Bounds {
        origin: point(px(position.0 - hx * scale), px(position.1 - hy * scale)),
        size: size(px(sprite_size), px(sprite_size)),
    }
}

/// Paint the tool cursor sprite at the OS cursor size with its `.curres` hotspot at `position`.
pub(super) fn painted_tool_cursor(window: &mut Window, position: (f32, f32), index: u8) {
    let idx = usize::from(index);
    if idx >= TOOL_COUNT {
        return;
    }
    let image = tool_image(idx);
    let sprite_size = crate::app::cursor::painted_cursor_size();
    let destination = tool_cursor_bounds(position, index, sprite_size);
    let _ = window.paint_image(
        destination,
        destination,
        Corners::default(),
        image,
        0,
        false,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_cursor_bounds_scale_with_the_requested_cursor_size() {
        let bounds = tool_cursor_bounds((400.0, 300.0), 0, 24.0);
        assert_eq!(bounds.origin, point(px(397.75), px(278.25)));
        assert_eq!(bounds.size, size(px(24.0), px(24.0)));
        for index in 1..=3 {
            let bounds = tool_cursor_bounds((100.0, 100.0), index, 32.0);
            assert_eq!(bounds.origin, point(px(97.5), px(98.5)));
            assert_eq!(bounds.size, size(px(32.0), px(32.0)));
        }
        let bounds = tool_cursor_bounds((100.0, 100.0), 4, 48.0);
        assert_eq!(bounds.origin, point(px(83.5), px(83.5)));
        assert_eq!(bounds.size, size(px(48.0), px(48.0)));
    }

    #[test]
    fn hotspots_come_from_the_curres_local_header() {
        assert_eq!(hotspot_for(0), (3.0, 29.0));
        assert_eq!(hotspot_for(1), (2.5, 1.5));
        assert_eq!(hotspot_for(4), (11.0, 11.0));
        assert_eq!(hotspot_for(5), (16.0, 16.0));
        assert_eq!(hotspot_for(6), (16.0, 16.0));
    }

    #[test]
    fn decode_tool_bgra_preserves_bottom_up_dib_channels() {
        let bgra = decode_tool_bgra(0);
        assert_eq!(bgra.len(), BITMAP_SIZE * BITMAP_SIZE * 4);
        let dib_bits = &RESOURCE[44..];
        let last_row = (BITMAP_SIZE - 1) * BITMAP_SIZE * 4;
        assert_eq!(
            &bgra[..BITMAP_SIZE * 4],
            &dib_bits[last_row..last_row + BITMAP_SIZE * 4]
        );
    }
}
