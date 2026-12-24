//! Paint the tool icon cursors from the embedded `tool_cursors.curres` bitmaps.

use std::sync::{Arc, OnceLock};

use gpui_kit::{Bounds, Corners, Pixels, RenderImage, Window, point, px, size};

const RECORD_LEN: usize = 4268;
const RESOURCE: &[u8] = include_bytes!("../../../assets/cursors/tool_cursors.curres");
const HOTSPOTS: [(u16, u16); 3] = [(4, 28), (24, 16), (9, 11)];

fn decode_tool_bgra(index: usize) -> Vec<u8> {
    let record = &RESOURCE[index * RECORD_LEN..(index + 1) * RECORD_LEN];
    let dib = &record[4..];
    let row_stride = 32 * 4;
    let bits = &dib[40..];
    let mut bgra = vec![0u8; 32 * 32 * 4];
    for row in 0..32 {
        let src_start = (31 - row) * row_stride;
        let dst_start = row * row_stride;
        bgra[dst_start..dst_start + row_stride]
            .copy_from_slice(&bits[src_start..src_start + row_stride]);
    }
    bgra
}

fn tool_image(index: usize) -> Arc<RenderImage> {
    static CACHE: [OnceLock<Arc<RenderImage>>; 3] =
        [OnceLock::new(), OnceLock::new(), OnceLock::new()];
    CACHE[index]
        .get_or_init(|| {
            let bgra = decode_tool_bgra(index);
            let Some(buffer) = ::image::ImageBuffer::from_raw(32, 32, bgra) else {
                unreachable!("tool cursor bitmap is 32x32");
            };
            Arc::new(RenderImage::new(vec![::image::Frame::new(buffer)]))
        })
        .clone()
}

fn hotspot_for(index: u8) -> (f32, f32) {
    let idx = usize::from(index.min(2));
    let (x, y) = HOTSPOTS[idx];
    (f32::from(x), f32::from(y))
}

fn tool_cursor_bounds(position: (f32, f32), index: u8) -> Bounds<Pixels> {
    let (hx, hy) = hotspot_for(index);
    Bounds {
        origin: point(px(position.0 - hx), px(position.1 - hy)),
        size: size(px(32.), px(32.)),
    }
}

/// Paint a 32px tool cursor sprite with its cur file hotspot at `position`.
pub(super) fn painted_tool_cursor(window: &mut Window, position: (f32, f32), index: u8) {
    let idx = usize::from(index.min(2));
    let image = tool_image(idx);
    let destination = tool_cursor_bounds(position, index);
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
    fn tool_cursor_bounds_use_unscaled_logical_pixels_and_hotspot() {
        let bounds = tool_cursor_bounds((400.0, 300.0), 0);
        assert_eq!(bounds.origin, point(px(396.0), px(272.0)));
        assert_eq!(bounds.size, size(px(32.0), px(32.0)));
        let bounds = tool_cursor_bounds((100.0, 100.0), 2);
        assert_eq!(bounds.origin, point(px(91.0), px(89.0)));
        assert_eq!(bounds.size, size(px(32.0), px(32.0)));
    }

    #[test]
    fn decode_tool_bgra_preserves_bottom_up_dib_channels() {
        let bgra = decode_tool_bgra(0);
        assert_eq!(bgra.len(), 32 * 32 * 4);
        let dib_bits = &RESOURCE[44..];
        let last_row = 31 * 32 * 4;
        assert_eq!(&bgra[..32 * 4], &dib_bits[last_row..last_row + 32 * 4]);
    }
}
