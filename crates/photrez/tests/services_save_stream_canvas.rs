//! The GPUI display seam for the save-stream fixture. The loader's canonical
//! RGBA is proven in `photrez-storage`; this test proves the display image
//! accepts those exact bytes, which is the one part that needs GPUI.

use photrez::display::canvas_bridge::CanvasImage;

const EXPECTED_RGBA: &[u8] = include_bytes!("fixtures/bounded-raster.rgba");

#[test]
fn the_save_stream_fixture_rgba_is_accepted_by_canvas_image() {
    let _image = CanvasImage::from_rgba(2, 1, EXPECTED_RGBA.to_vec())
        .expect("display seam accepts the exact verified RGBA");
}
