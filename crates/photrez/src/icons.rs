//! Original two-tier vector icon set for Photrez (AGPL-3.0-or-later).
//!
//! Tier 1 (tool and editor glyphs) pairs crisp outlines with solid cores.
//! Tier 2 (UI chrome glyphs) uses precision single-weight outlines only.
//!
//! Every non-brand SVG uses literal `#ffffff` so GPUI alpha-tinting works
//! without `currentColor`. Each constant bakes in its primary `stroke-width`;
//! call [`with_stroke`] when a call site needs a different weight.
//!
//! Render with `Icon::default().data(TOKEN)`; no `AssetSource` is needed.
//! `LOGO` and `GITHUB` are brand marks and carry no `stroke-width`.

use std::collections::HashMap;
use std::sync::Mutex;

/// Return a cached copy of `svg` with its root `stroke-width` replaced.
pub fn with_stroke(svg: &'static [u8], width: f32) -> &'static [u8] {
    #[allow(clippy::type_complexity)]
    static CACHE: Mutex<Option<HashMap<(usize, String), &'static [u8]>>> = Mutex::new(None);

    let target = format!("stroke-width=\"{}\"", fmt_width(width));
    let key = (svg.as_ptr() as usize, target.clone());

    let mut guard = CACHE.lock().unwrap_or_else(|e| e.into_inner());

    let cache = guard.get_or_insert_with(HashMap::new);
    if let Some(hit) = cache.get(&key) {
        return hit;
    }
    let text = String::from_utf8_lossy(svg);
    const MARK: &str = "stroke-width=\"";
    let Some(i) = text.find(MARK) else {
        return svg;
    };
    let value_start = i + MARK.len();
    let Some(rel) = text[value_start..].find('"') else {
        return svg;
    };
    let value_end = value_start + rel + 1;

    let replaced = format!("{}{}{}", &text[..i], target, &text[value_end..]);
    let out: &'static [u8] = Box::leak(replaced.into_bytes().into_boxed_slice());
    cache.insert(key, out);
    out
}

/// Format whole-number stroke widths without a trailing `.0`.
fn fmt_width(width: f32) -> String {
    if width.fract() == 0.0 {
        format!("{}", width as i64)
    } else {
        format!("{width}")
    }
}

pub const ALIGN_BOTTOM: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.85\" stroke-linecap=\"square\" stroke-linejoin=\"miter\" stroke-miterlimit=\"3\"><line x1=\"3.4\" y1=\"20.6\" x2=\"20.6\" y2=\"20.6\"/><rect x=\"5.8\" y=\"3.2\" width=\"4\" height=\"14.2\" rx=\"0.5\" fill=\"#ffffff\" stroke=\"none\"/><rect x=\"14.2\" y=\"7.8\" width=\"3.8\" height=\"8.8\" rx=\"0.5\"/></svg>";

pub const ALIGN_H: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.85\" stroke-linecap=\"square\" stroke-linejoin=\"miter\" stroke-miterlimit=\"3\"><line x1=\"12\" y1=\"3.4\" x2=\"12\" y2=\"20.6\"/><rect x=\"4.0\" y=\"5.8\" width=\"16.0\" height=\"4\" rx=\"0.5\" fill=\"#ffffff\" stroke=\"none\"/><rect x=\"7.2\" y=\"14.2\" width=\"9.6\" height=\"3.8\" rx=\"0.5\"/></svg>";

pub const ALIGN_LEFT: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.85\" stroke-linecap=\"square\" stroke-linejoin=\"miter\" stroke-miterlimit=\"3\"><line x1=\"3.4\" y1=\"3.4\" x2=\"3.4\" y2=\"20.6\"/><rect x=\"6.6\" y=\"5.8\" width=\"14.2\" height=\"4\" rx=\"0.5\" fill=\"#ffffff\" stroke=\"none\"/><rect x=\"7.4\" y=\"14.2\" width=\"8.8\" height=\"3.8\" rx=\"0.5\"/></svg>";

pub const ALIGN_RIGHT: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.85\" stroke-linecap=\"square\" stroke-linejoin=\"miter\" stroke-miterlimit=\"3\"><line x1=\"20.6\" y1=\"3.4\" x2=\"20.6\" y2=\"20.6\"/><rect x=\"3.2\" y=\"5.8\" width=\"14.2\" height=\"4\" rx=\"0.5\" fill=\"#ffffff\" stroke=\"none\"/><rect x=\"7.8\" y=\"14.2\" width=\"8.8\" height=\"3.8\" rx=\"0.5\"/></svg>";

pub const ALIGN_TEXT_CENTER: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.8\" stroke-linecap=\"square\" stroke-linejoin=\"miter\" stroke-miterlimit=\"3\"><line x1=\"3.5\" y1=\"6.2\" x2=\"20.5\" y2=\"6.2\"/><line x1=\"6.5\" y1=\"12\" x2=\"17.5\" y2=\"12\"/><line x1=\"4.6\" y1=\"17.8\" x2=\"19.4\" y2=\"17.8\"/></svg>";

pub const ALIGN_TEXT_LEFT: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.8\" stroke-linecap=\"square\" stroke-linejoin=\"miter\" stroke-miterlimit=\"3\"><line x1=\"3.5\" y1=\"6.2\" x2=\"20.5\" y2=\"6.2\"/><line x1=\"3.5\" y1=\"12\" x2=\"14.8\" y2=\"12\"/><line x1=\"3.5\" y1=\"17.8\" x2=\"18.5\" y2=\"17.8\"/></svg>";

pub const ALIGN_TEXT_RIGHT: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.8\" stroke-linecap=\"square\" stroke-linejoin=\"miter\" stroke-miterlimit=\"3\"><line x1=\"3.5\" y1=\"6.2\" x2=\"20.5\" y2=\"6.2\"/><line x1=\"9.2\" y1=\"12\" x2=\"20.5\" y2=\"12\"/><line x1=\"5.5\" y1=\"17.8\" x2=\"20.5\" y2=\"17.8\"/></svg>";

pub const ALIGN_TOP: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.85\" stroke-linecap=\"square\" stroke-linejoin=\"miter\" stroke-miterlimit=\"3\"><line x1=\"3.4\" y1=\"3.4\" x2=\"20.6\" y2=\"3.4\"/><rect x=\"5.8\" y=\"6.6\" width=\"4\" height=\"14.2\" rx=\"0.5\" fill=\"#ffffff\" stroke=\"none\"/><rect x=\"14.2\" y=\"7.4\" width=\"3.8\" height=\"8.8\" rx=\"0.5\"/></svg>";

pub const ALIGN_V: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.85\" stroke-linecap=\"square\" stroke-linejoin=\"miter\" stroke-miterlimit=\"3\"><line x1=\"3.4\" y1=\"12\" x2=\"20.6\" y2=\"12\"/><rect x=\"5.8\" y=\"4.0\" width=\"4\" height=\"16.0\" rx=\"0.5\" fill=\"#ffffff\" stroke=\"none\"/><rect x=\"14.2\" y=\"7.2\" width=\"3.8\" height=\"9.6\" rx=\"0.5\"/></svg>";

pub const APERTURE: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.8\" stroke-linecap=\"butt\" stroke-linejoin=\"miter\" stroke-miterlimit=\"3\"><circle cx=\"12\" cy=\"12\" r=\"9.4\"/><line x1=\"15.5\" y1=\"12\" x2=\"10.2\" y2=\"21.2\"/><line x1=\"13.8\" y1=\"15.0\" x2=\"3.1\" y2=\"15.0\"/><line x1=\"10.2\" y1=\"15.0\" x2=\"4.9\" y2=\"5.8\"/><line x1=\"8.5\" y1=\"12\" x2=\"13.8\" y2=\"2.8\"/><line x1=\"10.2\" y1=\"9.0\" x2=\"20.9\" y2=\"9.0\"/><line x1=\"13.8\" y1=\"9.0\" x2=\"19.1\" y2=\"18.2\"/></svg>";

pub const BRUSH: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.85\" stroke-linecap=\"butt\" stroke-linejoin=\"miter\" stroke-miterlimit=\"3\"><polygon points=\"11.0,9.8 19.8,2.0 22.0,4.2 14.2,13.0\" fill=\"#ffffff\" stroke=\"none\"/><polygon points=\"9.6,10.7 13.3,14.4 11.7,16.0 8.0,12.3\" fill=\"#ffffff\" stroke=\"none\"/><path d=\"M7.6 13.2C4.1 13.8 2.4 16.6 2.2 21.4C6.9 21.4 10.3 19.5 11.0 16.1Z\" fill=\"#ffffff\" stroke=\"none\"/></svg>";

pub const CHECK: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"2.2\" stroke-linecap=\"square\" stroke-linejoin=\"miter\" stroke-miterlimit=\"3\"><polyline points=\"4.2 12.4 9.4 17.6 19.8 6.8\"/></svg>";

pub const CHEVRON_DOWN: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.8\" stroke-linecap=\"square\" stroke-linejoin=\"miter\" stroke-miterlimit=\"3\"><polyline points=\"5.6 9.0 12 15.4 18.4 9.0\"/></svg>";

pub const CHEVRON_RIGHT: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.8\" stroke-linecap=\"square\" stroke-linejoin=\"miter\" stroke-miterlimit=\"3\"><polyline points=\"9.0 5.6 15.4 12 9.0 18.4\"/></svg>";

pub const CHEVRON_UP: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.8\" stroke-linecap=\"square\" stroke-linejoin=\"miter\" stroke-miterlimit=\"3\"><polyline points=\"5.6 15.0 12 8.6 18.4 15.0\"/></svg>";

pub const CIRCLE: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.85\" stroke-linecap=\"butt\" stroke-linejoin=\"miter\" stroke-miterlimit=\"3\"><circle cx=\"12\" cy=\"12\" r=\"9.5\"/></svg>";

pub const CIRCLE_DASHED: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.85\" stroke-linecap=\"butt\" stroke-linejoin=\"miter\" stroke-miterlimit=\"3\"><path d=\"M10.0 2.7A9.5 9.5 0 0 1 14.0 2.7\"/><path d=\"M17.2 4.1A9.5 9.5 0 0 1 19.9 6.8\"/><path d=\"M21.3 10.0A9.5 9.5 0 0 1 21.3 14.0\"/><path d=\"M19.9 17.2A9.5 9.5 0 0 1 17.2 19.9\"/><path d=\"M14.0 21.3A9.5 9.5 0 0 1 10.0 21.3\"/><path d=\"M6.8 19.9A9.5 9.5 0 0 1 4.1 17.2\"/><path d=\"M2.7 14.0A9.5 9.5 0 0 1 2.7 10.0\"/><path d=\"M4.1 6.8A9.5 9.5 0 0 1 6.8 4.1\"/></svg>";

pub const CLIPBOARD: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.8\" stroke-linecap=\"square\" stroke-linejoin=\"miter\" stroke-miterlimit=\"3\"><rect x=\"8.4\" y=\"2.8\" width=\"7.2\" height=\"3.2\" rx=\"0.5\" fill=\"#ffffff\" stroke=\"none\"/><path d=\"M8.4 4.8H5.0V21.0H19.0V4.8H15.6\"/></svg>";

pub const COLUMNS: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.8\" stroke-linecap=\"square\" stroke-linejoin=\"miter\" stroke-miterlimit=\"3\"><rect x=\"2.9\" y=\"4.4\" width=\"18.2\" height=\"15.2\" rx=\"0.6\"/><line x1=\"12\" y1=\"4.4\" x2=\"12\" y2=\"19.6\"/></svg>";

pub const COPY: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.8\" stroke-linecap=\"square\" stroke-linejoin=\"miter\" stroke-miterlimit=\"3\"><rect x=\"8.8\" y=\"8.8\" width=\"11.8\" height=\"11.8\" rx=\"0.6\"/><path d=\"M5.6 15.2H4.0A.6.6 0 0 1 3.4 14.6V4.0A.6.6 0 0 1 4.0 3.4H14.6A.6.6 0 0 1 15.2 4.0V5.6\"/></svg>";

pub const CROP: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.85\" stroke-linecap=\"butt\" stroke-linejoin=\"miter\" stroke-miterlimit=\"3\"><path d=\"M6.2 2.2V17.8H21.8\"/><path d=\"M2.2 6.2H4.1\"/><path d=\"M8.3 6.2H17.8V15.7\"/><path d=\"M17.8 19.9V21.8\"/></svg>";

pub const CURSOR: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.85\" stroke-linecap=\"butt\" stroke-linejoin=\"miter\" stroke-miterlimit=\"3\"><polygon points=\"2.5,2.2 2.5,14.8 6.3,11.3 12.2,10.7\" fill=\"#ffffff\" stroke=\"none\"/><line x1=\"16.8\" y1=\"12.0\" x2=\"16.8\" y2=\"21.2\"/><line x1=\"12.2\" y1=\"16.6\" x2=\"21.4\" y2=\"16.6\"/><polygon points=\"16.8,10.2 14.6,12.8 19.0,12.8\" fill=\"#ffffff\" stroke=\"none\"/><polygon points=\"16.8,23.0 14.6,20.4 19.0,20.4\" fill=\"#ffffff\" stroke=\"none\"/><polygon points=\"10.4,16.6 13.0,14.4 13.0,18.8\" fill=\"#ffffff\" stroke=\"none\"/><polygon points=\"23.2,16.6 20.6,14.4 20.6,18.8\" fill=\"#ffffff\" stroke=\"none\"/></svg>";

pub const DISTRIBUTE_H: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.85\" stroke-linecap=\"square\" stroke-linejoin=\"miter\" stroke-miterlimit=\"3\"><line x1=\"3.4\" y1=\"3.6\" x2=\"3.4\" y2=\"20.4\"/><line x1=\"20.6\" y1=\"3.6\" x2=\"20.6\" y2=\"20.4\"/><rect x=\"9.7\" y=\"5.2\" width=\"4.6\" height=\"13.6\" rx=\"0.5\" fill=\"#ffffff\" stroke=\"none\"/></svg>";

pub const DISTRIBUTE_V: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.85\" stroke-linecap=\"square\" stroke-linejoin=\"miter\" stroke-miterlimit=\"3\"><line x1=\"3.6\" y1=\"3.4\" x2=\"20.4\" y2=\"3.4\"/><line x1=\"3.6\" y1=\"20.6\" x2=\"20.4\" y2=\"20.6\"/><rect x=\"5.2\" y=\"9.7\" width=\"13.6\" height=\"4.6\" rx=\"0.5\" fill=\"#ffffff\" stroke=\"none\"/></svg>";

pub const ERASER: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.85\" stroke-linecap=\"butt\" stroke-linejoin=\"miter\" stroke-miterlimit=\"3\"><polygon points=\"15.0,2.2 8.4,8.8 15.2,15.6 21.8,9.0\" fill=\"#ffffff\" stroke=\"none\"/><path d=\"M9.1 8.1L2.6 14.6L6.8 18.8H11.2L15.9 14.1\"/><line x1=\"7.0\" y1=\"20.6\" x2=\"21.4\" y2=\"20.6\"/></svg>";

pub const EYE: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.8\" stroke-linecap=\"butt\" stroke-linejoin=\"miter\" stroke-miterlimit=\"3\"><path d=\"M2.2 12C4.9 7.3 8.2 5.4 12 5.4s7.1 1.9 9.8 6.6c-2.7 4.7-6.0 6.6-9.8 6.6S4.9 16.7 2.2 12Z\"/><circle cx=\"12\" cy=\"12\" r=\"2.7\" fill=\"#ffffff\" stroke=\"none\"/></svg>";

pub const FILE_TEXT: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.8\" stroke-linecap=\"square\" stroke-linejoin=\"miter\" stroke-miterlimit=\"3\"><path d=\"M14.2 3.0H5.0V21.0H19.0V7.8L14.2 3.0Z\"/><polyline points=\"14.2 3.0 14.2 7.8 19.0 7.8\"/><line x1=\"8.4\" y1=\"11.4\" x2=\"12.2\" y2=\"11.4\"/><line x1=\"8.4\" y1=\"14.6\" x2=\"15.6\" y2=\"14.6\"/><line x1=\"8.4\" y1=\"17.8\" x2=\"15.6\" y2=\"17.8\"/></svg>";

pub const FLATTEN: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.8\" stroke-linecap=\"butt\" stroke-linejoin=\"miter\" stroke-miterlimit=\"3\"><line x1=\"12\" y1=\"2.4\" x2=\"12\" y2=\"8.8\"/><polyline points=\"8.6 5.6 12 9.0 15.4 5.6\"/><rect x=\"3.2\" y=\"10.8\" width=\"17.6\" height=\"2.4\" fill=\"#ffffff\" stroke=\"none\"/><line x1=\"12\" y1=\"21.6\" x2=\"12\" y2=\"15.2\"/><polyline points=\"8.6 18.4 12 15.0 15.4 18.4\"/></svg>";

pub const FLIP_H: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.85\" stroke-linecap=\"butt\" stroke-linejoin=\"miter\" stroke-miterlimit=\"3\"><line x1=\"12\" y1=\"2.8\" x2=\"12\" y2=\"6.2\"/><line x1=\"12\" y1=\"9.8\" x2=\"12\" y2=\"14.2\"/><line x1=\"12\" y1=\"17.8\" x2=\"12\" y2=\"21.2\"/><polygon points=\"9.0,5.4 9.0,18.6 3.0,12\" fill=\"#ffffff\" stroke=\"none\"/><polygon points=\"15.0,5.6 15.0,18.4 20.8,12\"/></svg>";

pub const FLIP_V: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.85\" stroke-linecap=\"butt\" stroke-linejoin=\"miter\" stroke-miterlimit=\"3\"><line x1=\"2.8\" y1=\"12\" x2=\"6.2\" y2=\"12\"/><line x1=\"9.8\" y1=\"12\" x2=\"14.2\" y2=\"12\"/><line x1=\"17.8\" y1=\"12\" x2=\"21.2\" y2=\"12\"/><polygon points=\"5.4,9.0 18.6,9.0 12,3.0\" fill=\"#ffffff\" stroke=\"none\"/><polygon points=\"5.6,15.0 18.4,15.0 12,20.8\"/></svg>";

pub const FOLDER_PLUS: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.8\" stroke-linecap=\"square\" stroke-linejoin=\"miter\" stroke-miterlimit=\"3\"><path d=\"M2.9 19.6H21.1V7.6H12.4L10.2 4.4H2.9Z\"/><line x1=\"12\" y1=\"11.0\" x2=\"12\" y2=\"16.4\"/><line x1=\"9.3\" y1=\"13.7\" x2=\"14.7\" y2=\"13.7\"/></svg>";

/// Fill-based GitHub mark for the About dialog (no `stroke-width`).
pub const GITHUB: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"#ffffff\"> <path fill-rule=\"evenodd\" clip-rule=\"evenodd\" d=\"M12 2C6.477 2 2 6.484 2 12.017c0 4.425 2.865 8.18 6.839 9.504.5.092.682-.217.682-.483 0-.237-.008-.868-.013-1.703-2.782.605-3.369-1.343-3.369-1.343-.454-1.158-1.11-1.466-1.11-1.466-.908-.62.069-.608.069-.608 1.003.07 1.53 1.032 1.53 1.032.892 1.53 2.341 1.088 2.91.832.092-.647.35-1.088.636-1.338-2.22-.253-4.555-1.113-4.555-4.951 0-1.093.39-1.988 1.029-2.688-.103-.253-.446-1.272.098-2.65 0 0 .84-.27 2.75 1.026A9.564 9.564 0 0112 6.844c.85.004 1.705.115 2.504.337 1.909-1.296 2.747-1.027 2.747-1.027.546 1.379.202 2.398.1 2.651.64.7 1.028 1.595 1.028 2.688 0 3.848-2.339 4.695-4.566 4.943.359.309.678.92.678 1.855 0 1.338-.012 2.419-.012 2.747 0 .268.18.58.688.482A10.019 10.019 0 0022 12.017C22 6.484 17.522 2 12 2z\" /> </svg>";

pub const GLOBE: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.8\" stroke-linecap=\"butt\" stroke-linejoin=\"miter\" stroke-miterlimit=\"3\"><circle cx=\"12\" cy=\"12\" r=\"9.4\"/><line x1=\"2.6\" y1=\"12\" x2=\"21.4\" y2=\"12\"/><line x1=\"12\" y1=\"2.6\" x2=\"12\" y2=\"21.4\"/><path d=\"M12 2.6a4.2 9.4 0 0 0 0 18.8\"/><path d=\"M12 2.6a4.2 9.4 0 0 1 0 18.8\"/></svg>";

pub const GRID_3: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.8\" stroke-linecap=\"square\" stroke-linejoin=\"miter\" stroke-miterlimit=\"3\"><rect x=\"3.4\" y=\"3.4\" width=\"17.2\" height=\"17.2\" rx=\"0.6\"/><line x1=\"9.1\" y1=\"3.4\" x2=\"9.1\" y2=\"20.6\"/><line x1=\"14.9\" y1=\"3.4\" x2=\"14.9\" y2=\"20.6\"/><line x1=\"3.4\" y1=\"9.1\" x2=\"20.6\" y2=\"9.1\"/><line x1=\"3.4\" y1=\"14.9\" x2=\"20.6\" y2=\"14.9\"/></svg>";

pub const HISTORY: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.8\" stroke-linecap=\"butt\" stroke-linejoin=\"miter\" stroke-miterlimit=\"3\"><path d=\"M5.3 6.5A8.7 8.7 0 1 1 4.4 16.5\"/><polyline points=\"4.2 2.8 4.8 7.6 9.6 7.0\"/><polyline points=\"12 6.8 12 12 15.8 14.4\"/></svg>";

pub const IMAGE: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.8\" stroke-linecap=\"butt\" stroke-linejoin=\"miter\" stroke-miterlimit=\"3\"><rect x=\"2.9\" y=\"4.0\" width=\"18.2\" height=\"16.0\" rx=\"0.6\"/><circle cx=\"8.2\" cy=\"8.8\" r=\"1.45\" fill=\"#ffffff\" stroke=\"none\"/><polyline points=\"3.3 18.6 9.5 12.3 14.5 17.3 17.0 14.6 20.7 18.6\"/></svg>";

pub const IMAGE_PLUS: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.8\" stroke-linecap=\"butt\" stroke-linejoin=\"miter\" stroke-miterlimit=\"3\"><path d=\"M13.0 4.0H3.5A.6.6 0 0 0 2.9 4.6V19.4A.6.6 0 0 0 3.5 20.0H20.5A.6.6 0 0 0 21.1 19.4V11.0\"/><line x1=\"18.5\" y1=\"2.8\" x2=\"18.5\" y2=\"8.8\"/><line x1=\"15.5\" y1=\"5.8\" x2=\"21.5\" y2=\"5.8\"/><circle cx=\"8.2\" cy=\"8.8\" r=\"1.45\" fill=\"#ffffff\" stroke=\"none\"/><polyline points=\"3.3 18.6 9.5 12.3 14.5 17.3 17.0 14.6 20.7 18.6\"/></svg>";

pub const INVERT_SELECTION: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.8\" stroke-linecap=\"square\" stroke-linejoin=\"miter\" stroke-miterlimit=\"3\"><path d=\"M3.4 3.4H20.6V20.6H3.4ZM8.4 8.4V15.6H15.6V8.4Z\" fill=\"#ffffff\" fill-opacity=\"0.34\" fill-rule=\"evenodd\" stroke=\"none\"/><rect x=\"3.4\" y=\"3.4\" width=\"17.2\" height=\"17.2\" rx=\"0.6\"/><rect x=\"8.4\" y=\"8.4\" width=\"7.2\" height=\"7.2\"/></svg>";

pub const LAYERS: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.85\" stroke-linecap=\"butt\" stroke-linejoin=\"miter\" stroke-miterlimit=\"3\"><polygon points=\"12,3.0 21.0,7.5 12,12.0 3.0,7.5\" fill=\"#ffffff\" stroke=\"none\"/><polyline points=\"3.2 12.4 12 16.7 20.8 12.4\"/><polyline points=\"3.2 16.8 12 21.1 20.8 16.8\"/></svg>";

pub const LINK: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.8\" stroke-linecap=\"butt\" stroke-linejoin=\"miter\" stroke-miterlimit=\"3\"><path d=\"M10.7 8.7L15.1 4.3C16.9 2.5 21.5 7.1 19.7 8.9L15.3 13.3\"/><path d=\"M13.3 15.3L8.9 19.7C7.1 21.5 2.5 16.9 4.3 15.1L8.7 10.7\"/><line x1=\"9.0\" y1=\"15.0\" x2=\"15.0\" y2=\"9.0\"/></svg>";

pub const LOCK: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.8\" stroke-linecap=\"butt\" stroke-linejoin=\"miter\" stroke-miterlimit=\"3\"><rect x=\"4.4\" y=\"10.4\" width=\"15.2\" height=\"10.2\" rx=\"0.6\"/><path d=\"M8.0 10.4V7.2a4.0 4.0 0 0 1 8.0 0v3.2\"/><line x1=\"12\" y1=\"13.8\" x2=\"12\" y2=\"17.2\"/></svg>";

pub const LOCK_ALPHA: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.8\" stroke-linecap=\"square\" stroke-linejoin=\"miter\" stroke-miterlimit=\"3\"><rect x=\"3.4\" y=\"3.4\" width=\"17.2\" height=\"17.2\" rx=\"0.6\"/><rect x=\"4.2\" y=\"4.2\" width=\"5.2\" height=\"5.2\" fill=\"#ffffff\" fill-opacity=\"0.78\" stroke=\"none\"/><rect x=\"14.6\" y=\"4.2\" width=\"5.2\" height=\"5.2\" fill=\"#ffffff\" fill-opacity=\"0.78\" stroke=\"none\"/><rect x=\"9.4\" y=\"9.4\" width=\"5.2\" height=\"5.2\" fill=\"#ffffff\" fill-opacity=\"0.78\" stroke=\"none\"/><rect x=\"4.2\" y=\"14.6\" width=\"5.2\" height=\"5.2\" fill=\"#ffffff\" fill-opacity=\"0.78\" stroke=\"none\"/><rect x=\"14.6\" y=\"14.6\" width=\"5.2\" height=\"5.2\" fill=\"#ffffff\" fill-opacity=\"0.78\" stroke=\"none\"/></svg>";

/// Shared project logo asset for title bar and dialog chrome.
pub const LOGO: &[u8] = include_bytes!("../../../logo.svg");

pub const MAXIMIZE: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.8\" stroke-linecap=\"square\" stroke-linejoin=\"miter\" stroke-miterlimit=\"3\"><polyline points=\"14.2 3.8 20.2 3.8 20.2 9.8\"/><line x1=\"19.8\" y1=\"4.2\" x2=\"14\" y2=\"10\"/><polyline points=\"9.8 20.2 3.8 20.2 3.8 14.2\"/><line x1=\"4.2\" y1=\"19.8\" x2=\"10\" y2=\"14\"/></svg>";

pub const MERGE_DOWN: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.8\" stroke-linecap=\"butt\" stroke-linejoin=\"miter\" stroke-miterlimit=\"3\"><line x1=\"12\" y1=\"2.8\" x2=\"12\" y2=\"13.6\"/><polyline points=\"7.8 9.6 12 13.8 16.2 9.6\"/><polyline points=\"3.2 15.2 12 20.2 20.8 15.2\"/></svg>";

pub const MINUS: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.8\" stroke-linecap=\"square\" stroke-linejoin=\"miter\" stroke-miterlimit=\"3\"><line x1=\"4.8\" y1=\"12\" x2=\"19.2\" y2=\"12\"/></svg>";

pub const MORE: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.8\" stroke-linecap=\"square\" stroke-linejoin=\"miter\" stroke-miterlimit=\"3\"><circle cx=\"5.2\" cy=\"12\" r=\"1.6\" fill=\"#ffffff\" stroke=\"none\"/><circle cx=\"12\" cy=\"12\" r=\"1.6\" fill=\"#ffffff\" stroke=\"none\"/><circle cx=\"18.8\" cy=\"12\" r=\"1.6\" fill=\"#ffffff\" stroke=\"none\"/></svg>";

pub const MOVE: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.8\" stroke-linecap=\"butt\" stroke-linejoin=\"miter\" stroke-miterlimit=\"3\"><line x1=\"12\" y1=\"4.0\" x2=\"12\" y2=\"20.0\"/><line x1=\"4.0\" y1=\"12\" x2=\"20.0\" y2=\"12\"/><polyline points=\"8.6 6.6 12 3.2 15.4 6.6\"/><polyline points=\"8.6 17.4 12 20.8 15.4 17.4\"/><polyline points=\"6.6 8.6 3.2 12 6.6 15.4\"/><polyline points=\"17.4 8.6 20.8 12 17.4 15.4\"/></svg>";

pub const PAINT_BUCKET: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.85\" stroke-linecap=\"butt\" stroke-linejoin=\"miter\" stroke-miterlimit=\"3\"><polygon points=\"10.2,3.4 18.4,11.6 10.2,19.8 2.0,11.6\"/><polygon points=\"2.8,11.6 17.6,11.6 10.2,19.0\" fill=\"#ffffff\" stroke=\"none\"/><line x1=\"5.8\" y1=\"2.2\" x2=\"11.2\" y2=\"7.6\"/><path d=\"M19.8 13.4C21.4 15.8 22.2 17.3 22.2 18.7A2.4 2.4 0 1 1 17.4 18.7C17.4 17.3 18.2 15.8 19.8 13.4Z\" fill=\"#ffffff\" stroke=\"none\"/></svg>";

pub const PALETTE: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.8\" stroke-linecap=\"butt\" stroke-linejoin=\"miter\" stroke-miterlimit=\"3\"><path d=\"M12 2.7a9.3 9.3 0 1 0 0 18.6h1.3a2.2 2.2 0 0 0 1.6-3.6l-.3-.4a2.0 2.0 0 0 1 1.6-3.2h2.3a2.8 2.8 0 0 0 2.8-2.8A9.3 9.3 0 0 0 12 2.7Z\"/><circle cx=\"7.2\" cy=\"11.2\" r=\"1.3\" fill=\"#ffffff\" stroke=\"none\"/><circle cx=\"10.0\" cy=\"7.2\" r=\"1.3\" fill=\"#ffffff\" stroke=\"none\"/><circle cx=\"15.0\" cy=\"7.2\" r=\"1.3\" fill=\"#ffffff\" stroke=\"none\"/></svg>";

pub const PANEL_RIGHT_CLOSE: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.8\" stroke-linecap=\"square\" stroke-linejoin=\"miter\" stroke-miterlimit=\"3\"><rect x=\"2.9\" y=\"4.4\" width=\"18.2\" height=\"15.2\" rx=\"0.6\"/><line x1=\"15.2\" y1=\"4.4\" x2=\"15.2\" y2=\"19.6\"/><polyline points=\"7.8 9.3 10.6 12 7.8 14.7\"/></svg>";

pub const PANEL_RIGHT_OPEN: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.8\" stroke-linecap=\"square\" stroke-linejoin=\"miter\" stroke-miterlimit=\"3\"><rect x=\"2.9\" y=\"4.4\" width=\"18.2\" height=\"15.2\" rx=\"0.6\"/><line x1=\"15.2\" y1=\"4.4\" x2=\"15.2\" y2=\"19.6\"/><polyline points=\"10.6 9.3 7.8 12 10.6 14.7\"/></svg>";

pub const PIPETTE: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.85\" stroke-linecap=\"butt\" stroke-linejoin=\"miter\" stroke-miterlimit=\"3\"><path d=\"M11.2 9.4L4.7 15.9L4.0 18.3L2.6 21.4L5.7 20.0L8.1 19.3L14.6 12.8\"/><line x1=\"9.4\" y1=\"7.6\" x2=\"16.4\" y2=\"14.6\"/><path d=\"M11.7 8.1L16.0 3.8C17.4 2.4 19.4 2.5 20.5 3.5C21.5 4.6 21.6 6.6 20.2 8.0L15.9 12.3Z\" fill=\"#ffffff\" stroke=\"none\"/></svg>";

pub const PLUS: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.8\" stroke-linecap=\"square\" stroke-linejoin=\"miter\" stroke-miterlimit=\"3\"><line x1=\"12\" y1=\"4.4\" x2=\"12\" y2=\"19.6\"/><line x1=\"4.4\" y1=\"12\" x2=\"19.6\" y2=\"12\"/></svg>";

pub const RECTANGLE: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.85\" stroke-linecap=\"butt\" stroke-linejoin=\"miter\" stroke-miterlimit=\"3\"><rect x=\"2.9\" y=\"5.1\" width=\"18.2\" height=\"13.8\" rx=\"0.6\"/></svg>";

pub const REDO: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.8\" stroke-linecap=\"butt\" stroke-linejoin=\"miter\" stroke-miterlimit=\"3\"><polyline points=\"15.4 4.8 20.0 9.4 15.4 14.0\"/><path d=\"M19.2 9.4H9.2A4.7 4.7 0 0 0 9.2 18.8H15.0\"/></svg>";

pub const ROTATE: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.8\" stroke-linecap=\"butt\" stroke-linejoin=\"miter\" stroke-miterlimit=\"3\"><path d=\"M4.0 9.0A8.5 8.5 0 0 1 19.1 7.2\"/><polyline points=\"20.2 3.2 19.6 8.0 14.8 7.4\"/><path d=\"M20.0 15.0A8.5 8.5 0 0 1 4.9 16.8\"/><polyline points=\"3.8 20.8 4.4 16.0 9.2 16.6\"/></svg>";

pub const ROTATE_CCW: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.8\" stroke-linecap=\"butt\" stroke-linejoin=\"miter\" stroke-miterlimit=\"3\"><path d=\"M5.4 6.5A8.6 8.6 0 1 1 4.5 16.4\"/><polyline points=\"4.3 2.8 4.9 7.6 9.7 7.0\"/></svg>";

pub const ROTATE_CW: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.8\" stroke-linecap=\"butt\" stroke-linejoin=\"miter\" stroke-miterlimit=\"3\"><path d=\"M18.6 6.5A8.6 8.6 0 1 0 19.5 16.4\"/><polyline points=\"19.7 2.8 19.1 7.6 14.3 7.0\"/></svg>";

pub const SCISSORS: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.8\" stroke-linecap=\"butt\" stroke-linejoin=\"miter\" stroke-miterlimit=\"3\"><circle cx=\"6.2\" cy=\"6.8\" r=\"2.9\"/><circle cx=\"6.2\" cy=\"17.2\" r=\"2.9\"/><line x1=\"8.6\" y1=\"8.5\" x2=\"20.8\" y2=\"17.6\"/><line x1=\"8.6\" y1=\"15.5\" x2=\"20.8\" y2=\"6.4\"/></svg>";

pub const SHAPE_ARROW: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.85\" stroke-linecap=\"butt\" stroke-linejoin=\"miter\" stroke-miterlimit=\"3\"><line x1=\"3\" y1=\"12\" x2=\"19.6\" y2=\"12\"/><polyline points=\"13.4,5.6 19.8,12 13.4,18.4\"/></svg>";

pub const SHAPE_BUBBLE: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.85\" stroke-linecap=\"butt\" stroke-linejoin=\"miter\" stroke-miterlimit=\"3\"><polygon points=\"3.1,4.2 20.9,4.2 20.9,15.8 8.8,15.8 3.1,20.2\"/></svg>";

pub const SHAPE_DIAMOND: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.85\" stroke-linecap=\"butt\" stroke-linejoin=\"miter\" stroke-miterlimit=\"3\"><polygon points=\"12,2.4 21.6,12 12,21.6 2.4,12\"/></svg>";

pub const SHAPE_HEART: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.85\" stroke-linecap=\"butt\" stroke-linejoin=\"miter\" stroke-miterlimit=\"3\"><path d=\"M12 20.8C9.0 18.6 2.8 14.4 2.8 9.2 2.8 5.9 5.3 3.5 8.6 3.5c1.6 0 3.0.9 3.4 2.2 .4-1.3 1.8-2.2 3.4-2.2 3.3 0 5.8 2.4 5.8 5.7 0 5.2-6.2 9.4-9.2 11.6z\"/></svg>";

pub const SHAPE_HEXAGON: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.85\" stroke-linecap=\"butt\" stroke-linejoin=\"miter\" stroke-miterlimit=\"3\"><polygon points=\"7.5,3.5 16.5,3.5 21.2,12 16.5,20.5 7.5,20.5 2.8,12\"/></svg>";

pub const SHAPE_LINE: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.85\" stroke-linecap=\"square\" stroke-linejoin=\"miter\" stroke-miterlimit=\"3\"><line x1=\"3.8\" y1=\"20.2\" x2=\"20.2\" y2=\"3.8\"/></svg>";

pub const SHAPE_STAR: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.85\" stroke-linecap=\"butt\" stroke-linejoin=\"miter\" stroke-miterlimit=\"3\"><polygon points=\"12,2.4 14.9,8.5 21.6,9.5 16.7,14.2 17.9,20.8 12,17.6 6.1,20.8 7.3,14.2 2.4,9.5 9.1,8.5\"/></svg>";

pub const SHAPE_TRIANGLE: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.85\" stroke-linecap=\"butt\" stroke-linejoin=\"miter\" stroke-miterlimit=\"3\"><polygon points=\"12,3.2 21.0,19.8 3.0,19.8\"/></svg>";

pub const SHARPEN: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.8\" stroke-linecap=\"butt\" stroke-linejoin=\"miter\" stroke-miterlimit=\"3\"><polygon points=\"12,3.2 20.8,19.8 3.2,19.8\"/><polygon points=\"12,3.2 12,19.8 3.2,19.8\" fill=\"#ffffff\" fill-opacity=\"0.35\" stroke=\"none\"/></svg>";

pub const SLIDERS: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.8\" stroke-linecap=\"butt\" stroke-linejoin=\"miter\" stroke-miterlimit=\"3\"><line x1=\"5.2\" y1=\"3.2\" x2=\"5.2\" y2=\"6.0\"/><line x1=\"5.2\" y1=\"10.4\" x2=\"5.2\" y2=\"20.8\"/><rect x=\"3.3\" y=\"6.4\" width=\"3.8\" height=\"3.0\" rx=\"0.4\" fill=\"#ffffff\" stroke=\"none\"/><line x1=\"12\" y1=\"3.2\" x2=\"12\" y2=\"13.4\"/><line x1=\"12\" y1=\"17.8\" x2=\"12\" y2=\"20.8\"/><rect x=\"10.1\" y=\"13.8\" width=\"3.8\" height=\"3.0\" rx=\"0.4\" fill=\"#ffffff\" stroke=\"none\"/><line x1=\"18.8\" y1=\"3.2\" x2=\"18.8\" y2=\"8.2\"/><line x1=\"18.8\" y1=\"12.6\" x2=\"18.8\" y2=\"20.8\"/><rect x=\"16.9\" y=\"8.6\" width=\"3.8\" height=\"3.0\" rx=\"0.4\" fill=\"#ffffff\" stroke=\"none\"/></svg>";

pub const SMARTPHONE: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.8\" stroke-linecap=\"square\" stroke-linejoin=\"miter\" stroke-miterlimit=\"3\"><rect x=\"5.5\" y=\"2.8\" width=\"13.0\" height=\"18.4\" rx=\"0.9\"/><line x1=\"10.4\" y1=\"18.0\" x2=\"13.6\" y2=\"18.0\"/></svg>";

pub const SPLINE: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.8\" stroke-linecap=\"butt\" stroke-linejoin=\"miter\" stroke-miterlimit=\"3\"><polyline points=\"3.6 3.2 3.6 20.4 20.8 20.4\"/><path d=\"M5.2 18.6C10.2 18.6 10.0 6.0 19.8 5.2\"/><rect x=\"7.4\" y=\"15.3\" width=\"2.8\" height=\"2.8\" fill=\"#ffffff\" stroke=\"none\"/><rect x=\"13.0\" y=\"6.7\" width=\"2.8\" height=\"2.8\" fill=\"#ffffff\" stroke=\"none\"/></svg>";

pub const SPLIT_H: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.8\" stroke-linecap=\"square\" stroke-linejoin=\"miter\" stroke-miterlimit=\"3\"><path d=\"M3.0 6.2H7.2V17.8H3.0\"/><path d=\"M21.0 6.2H16.8V17.8H21.0\"/><rect x=\"10.6\" y=\"3.5\" width=\"2.8\" height=\"17.0\" rx=\"0.4\" fill=\"#ffffff\" stroke=\"none\"/></svg>";

pub const SQUARE: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"2\" stroke-linecap=\"square\" stroke-linejoin=\"miter\" stroke-miterlimit=\"3\"><rect x=\"3\" y=\"3\" width=\"18\" height=\"18\" rx=\"0.5\"/></svg>";

pub const SQUARE_DASHED: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.85\" stroke-linecap=\"butt\" stroke-linejoin=\"miter\" stroke-miterlimit=\"3\"><path d=\"M3.4 7.6V3.4H7.6M16.4 3.4H20.6V7.6M20.6 16.4V20.6H16.4M7.6 20.6H3.4V16.4\"/><line x1=\"9.9\" y1=\"3.4\" x2=\"14.1\" y2=\"3.4\"/><line x1=\"9.9\" y1=\"20.6\" x2=\"14.1\" y2=\"20.6\"/><line x1=\"3.4\" y1=\"9.9\" x2=\"3.4\" y2=\"14.1\"/><line x1=\"20.6\" y1=\"9.9\" x2=\"20.6\" y2=\"14.1\"/></svg>";

pub const STAR: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.8\" stroke-linecap=\"butt\" stroke-linejoin=\"miter\" stroke-miterlimit=\"3\"><polygon points=\"12,2.6 14.9,8.6 21.4,9.6 16.7,14.2 17.8,20.6 12,17.5 6.2,20.6 7.3,14.2 2.6,9.6 9.1,8.6\"/></svg>";

pub const STAR_FILLED: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.8\" stroke-linecap=\"butt\" stroke-linejoin=\"miter\" stroke-miterlimit=\"3\"><polygon points=\"12,3.2 14.7,8.8 20.8,9.7 16.4,14.0 17.4,20.0 12,17.1 6.6,20.0 7.6,14.0 3.2,9.7 9.3,8.8\" fill=\"#ffffff\" stroke=\"none\"/></svg>";

pub const SUN: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.8\" stroke-linecap=\"butt\" stroke-linejoin=\"miter\" stroke-miterlimit=\"3\"><circle cx=\"12\" cy=\"12\" r=\"4.2\"/><line x1=\"18.6\" y1=\"12\" x2=\"21.6\" y2=\"12\"/><line x1=\"16.7\" y1=\"16.7\" x2=\"18.8\" y2=\"18.8\"/><line x1=\"12\" y1=\"18.6\" x2=\"12\" y2=\"21.6\"/><line x1=\"7.3\" y1=\"16.7\" x2=\"5.2\" y2=\"18.8\"/><line x1=\"5.4\" y1=\"12\" x2=\"2.4\" y2=\"12\"/><line x1=\"7.3\" y1=\"7.3\" x2=\"5.2\" y2=\"5.2\"/><line x1=\"12\" y1=\"5.4\" x2=\"12\" y2=\"2.4\"/><line x1=\"16.7\" y1=\"7.3\" x2=\"18.8\" y2=\"5.2\"/></svg>";

pub const SWAP: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.8\" stroke-linecap=\"butt\" stroke-linejoin=\"miter\" stroke-miterlimit=\"3\"><line x1=\"20.2\" y1=\"7.4\" x2=\"4.8\" y2=\"7.4\"/><polyline points=\"8.4 3.8 4.6 7.4 8.4 11.0\"/><line x1=\"3.8\" y1=\"16.6\" x2=\"19.2\" y2=\"16.6\"/><polyline points=\"15.6 13.0 19.4 16.6 15.6 20.2\"/></svg>";

pub const SWAP_COLORS: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.8\" stroke-linecap=\"butt\" stroke-linejoin=\"miter\" stroke-miterlimit=\"3\"><path d=\"M6.4 6.2H15.2A2.6 2.6 0 0 1 17.8 8.8V17.6\"/><polyline points=\"9.8 3.0 6.4 6.2 9.8 9.4\"/><polyline points=\"14.6 14.2 17.8 17.6 21.0 14.2\"/></svg>";

pub const SWATCH: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.85\" stroke-linecap=\"butt\" stroke-linejoin=\"miter\" stroke-miterlimit=\"3\"><rect x=\"3.7\" y=\"6.0\" width=\"4.0\" height=\"12.0\" fill=\"#ffffff\" fill-opacity=\"0.92\" stroke=\"none\"/><rect x=\"7.7\" y=\"6.0\" width=\"4.0\" height=\"12.0\" fill=\"#ffffff\" fill-opacity=\"0.50\" stroke=\"none\"/><rect x=\"11.7\" y=\"6.0\" width=\"3.8\" height=\"12.0\" fill=\"#ffffff\" fill-opacity=\"0.20\" stroke=\"none\"/><rect x=\"3.1\" y=\"5.4\" width=\"17.8\" height=\"13.2\" rx=\"0.6\"/></svg>";

pub const TRASH: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.8\" stroke-linecap=\"square\" stroke-linejoin=\"miter\" stroke-miterlimit=\"3\"><line x1=\"3.6\" y1=\"6.4\" x2=\"20.4\" y2=\"6.4\"/><path d=\"M8.8 6.4V3.6H15.2V6.4\"/><path d=\"M5.8 6.4L6.8 20.4H17.2L18.2 6.4\"/><line x1=\"10.1\" y1=\"10.4\" x2=\"10.3\" y2=\"16.6\"/><line x1=\"13.9\" y1=\"10.4\" x2=\"13.7\" y2=\"16.6\"/></svg>";

pub const TYPE: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.85\" stroke-linecap=\"square\" stroke-linejoin=\"miter\" stroke-miterlimit=\"3\"><rect x=\"4.2\" y=\"4.2\" width=\"15.6\" height=\"2.1\" fill=\"#ffffff\" stroke=\"none\"/><rect x=\"4.2\" y=\"6.3\" width=\"2.0\" height=\"2.0\" fill=\"#ffffff\" stroke=\"none\"/><rect x=\"17.8\" y=\"6.3\" width=\"2.0\" height=\"2.0\" fill=\"#ffffff\" stroke=\"none\"/><rect x=\"10.9\" y=\"6.3\" width=\"2.2\" height=\"11.6\" fill=\"#ffffff\" stroke=\"none\"/><rect x=\"7.8\" y=\"17.9\" width=\"8.4\" height=\"2.0\" fill=\"#ffffff\" stroke=\"none\"/></svg>";

pub const UNDO: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.8\" stroke-linecap=\"butt\" stroke-linejoin=\"miter\" stroke-miterlimit=\"3\"><polyline points=\"8.6 4.8 4.0 9.4 8.6 14.0\"/><path d=\"M4.8 9.4H14.8A4.7 4.7 0 0 1 14.8 18.8H9.0\"/></svg>";

pub const UNLINK: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.8\" stroke-linecap=\"butt\" stroke-linejoin=\"miter\" stroke-miterlimit=\"3\"><path d=\"M12.2 7.6L15.3 4.5C17.1 2.7 21.3 6.9 19.5 8.7L16.4 11.8\"/><path d=\"M7.6 12.2L4.5 15.3C2.7 17.1 6.9 21.3 8.7 19.5L11.8 16.4\"/><line x1=\"8.6\" y1=\"8.6\" x2=\"6.2\" y2=\"6.2\"/><line x1=\"15.4\" y1=\"15.4\" x2=\"17.8\" y2=\"17.8\"/></svg>";

pub const UNLOCK: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.8\" stroke-linecap=\"butt\" stroke-linejoin=\"miter\" stroke-miterlimit=\"3\"><rect x=\"4.4\" y=\"10.4\" width=\"15.2\" height=\"10.2\" rx=\"0.6\"/><path d=\"M8.0 10.4V7.2a4.0 4.0 0 0 1 7.5-1.8\"/><line x1=\"12\" y1=\"13.8\" x2=\"12\" y2=\"17.2\"/></svg>";

pub const X: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.8\" stroke-linecap=\"square\" stroke-linejoin=\"miter\" stroke-miterlimit=\"3\"><line x1=\"5.5\" y1=\"5.5\" x2=\"18.5\" y2=\"18.5\"/><line x1=\"18.5\" y1=\"5.5\" x2=\"5.5\" y2=\"18.5\"/></svg>";

#[cfg(test)]
mod tests {
    use super::*;

    const NON_BRAND_ICONS: &[(&str, &[u8])] = &[
        ("ALIGN_BOTTOM", ALIGN_BOTTOM),
        ("ALIGN_H", ALIGN_H),
        ("ALIGN_LEFT", ALIGN_LEFT),
        ("ALIGN_RIGHT", ALIGN_RIGHT),
        ("ALIGN_TEXT_CENTER", ALIGN_TEXT_CENTER),
        ("ALIGN_TEXT_LEFT", ALIGN_TEXT_LEFT),
        ("ALIGN_TEXT_RIGHT", ALIGN_TEXT_RIGHT),
        ("ALIGN_TOP", ALIGN_TOP),
        ("ALIGN_V", ALIGN_V),
        ("APERTURE", APERTURE),
        ("BRUSH", BRUSH),
        ("CHECK", CHECK),
        ("CHEVRON_DOWN", CHEVRON_DOWN),
        ("CHEVRON_RIGHT", CHEVRON_RIGHT),
        ("CHEVRON_UP", CHEVRON_UP),
        ("CIRCLE", CIRCLE),
        ("CIRCLE_DASHED", CIRCLE_DASHED),
        ("CLIPBOARD", CLIPBOARD),
        ("COLUMNS", COLUMNS),
        ("COPY", COPY),
        ("CROP", CROP),
        ("CURSOR", CURSOR),
        ("DISTRIBUTE_H", DISTRIBUTE_H),
        ("DISTRIBUTE_V", DISTRIBUTE_V),
        ("ERASER", ERASER),
        ("EYE", EYE),
        ("FILE_TEXT", FILE_TEXT),
        ("FLATTEN", FLATTEN),
        ("FLIP_H", FLIP_H),
        ("FLIP_V", FLIP_V),
        ("FOLDER_PLUS", FOLDER_PLUS),
        ("GLOBE", GLOBE),
        ("GRID_3", GRID_3),
        ("HISTORY", HISTORY),
        ("IMAGE", IMAGE),
        ("IMAGE_PLUS", IMAGE_PLUS),
        ("INVERT_SELECTION", INVERT_SELECTION),
        ("LAYERS", LAYERS),
        ("LINK", LINK),
        ("LOCK", LOCK),
        ("LOCK_ALPHA", LOCK_ALPHA),
        ("MAXIMIZE", MAXIMIZE),
        ("MERGE_DOWN", MERGE_DOWN),
        ("MINUS", MINUS),
        ("MORE", MORE),
        ("MOVE", MOVE),
        ("PAINT_BUCKET", PAINT_BUCKET),
        ("PALETTE", PALETTE),
        ("PANEL_RIGHT_CLOSE", PANEL_RIGHT_CLOSE),
        ("PANEL_RIGHT_OPEN", PANEL_RIGHT_OPEN),
        ("PIPETTE", PIPETTE),
        ("PLUS", PLUS),
        ("RECTANGLE", RECTANGLE),
        ("REDO", REDO),
        ("ROTATE", ROTATE),
        ("ROTATE_CCW", ROTATE_CCW),
        ("ROTATE_CW", ROTATE_CW),
        ("SCISSORS", SCISSORS),
        ("SHAPE_ARROW", SHAPE_ARROW),
        ("SHAPE_BUBBLE", SHAPE_BUBBLE),
        ("SHAPE_DIAMOND", SHAPE_DIAMOND),
        ("SHAPE_HEART", SHAPE_HEART),
        ("SHAPE_HEXAGON", SHAPE_HEXAGON),
        ("SHAPE_LINE", SHAPE_LINE),
        ("SHAPE_STAR", SHAPE_STAR),
        ("SHAPE_TRIANGLE", SHAPE_TRIANGLE),
        ("SHARPEN", SHARPEN),
        ("SLIDERS", SLIDERS),
        ("SMARTPHONE", SMARTPHONE),
        ("SPLINE", SPLINE),
        ("SPLIT_H", SPLIT_H),
        ("SQUARE", SQUARE),
        ("SQUARE_DASHED", SQUARE_DASHED),
        ("STAR", STAR),
        ("STAR_FILLED", STAR_FILLED),
        ("SUN", SUN),
        ("SWAP", SWAP),
        ("SWAP_COLORS", SWAP_COLORS),
        ("SWATCH", SWATCH),
        ("TRASH", TRASH),
        ("TYPE", TYPE),
        ("UNDO", UNDO),
        ("UNLINK", UNLINK),
        ("UNLOCK", UNLOCK),
        ("X", X),
    ];

    #[test]
    fn icons_are_well_formed() {
        assert_eq!(NON_BRAND_ICONS.len(), 85, "expected all 85 non-brand icons");
        for &(name, bytes) in NON_BRAND_ICONS {
            let text =
                std::str::from_utf8(bytes).unwrap_or_else(|_| panic!("{name} must be valid UTF-8"));
            assert!(text.starts_with("<svg "), "{name} must start with '<svg '");
            assert!(text.ends_with("</svg>"), "{name} must end with '</svg>'");
            assert!(
                text.contains("viewBox=\"0 0 24 24\""),
                "{name} must declare viewBox=\"0 0 24 24\""
            );
            assert!(
                text.contains("stroke=\"#ffffff\""),
                "{name} must use literal stroke=\"#ffffff\""
            );
            assert_eq!(
                text.matches("stroke-width=\"").count(),
                1,
                "{name} must carry exactly one root stroke-width attribute"
            );
            let lower = text.to_ascii_lowercase();
            assert!(
                !lower.contains("currentcolor"),
                "{name} must not use currentColor"
            );
            assert!(
                !lower.contains("lucide"),
                "{name} must not reference legacy icon set"
            );
        }
    }

    #[test]
    fn brand_marks_are_preserved() {
        assert!(
            super::LOGO == include_bytes!("../../../logo.svg"),
            "the rendered logo must use the project asset without a separate SVG copy"
        );
        let github = std::str::from_utf8(GITHUB).expect("GITHUB must be valid UTF-8");
        assert!(
            github.starts_with("<svg "),
            "GITHUB must start with '<svg '"
        );
        assert!(github.ends_with("</svg>"), "GITHUB must end with '</svg>'");
        assert!(
            github.contains("fill=\"#ffffff\""),
            "GITHUB must remain a fill-based white mark"
        );
        assert!(
            !github.contains("stroke-width=\""),
            "GITHUB must carry no stroke-width attribute"
        );
    }

    #[test]
    fn with_stroke_rewrite_semantics() {
        let same = with_stroke(LOGO, 1.75);
        assert!(
            std::ptr::eq(same.as_ptr(), LOGO.as_ptr()),
            "logo has no stroke-width; must be returned without allocation"
        );

        let same_github = with_stroke(GITHUB, 1.75);
        assert!(
            std::ptr::eq(same_github.as_ptr(), GITHUB.as_ptr()),
            "GITHUB has no stroke-width; must be returned without allocation"
        );

        for &(name, bytes) in NON_BRAND_ICONS {
            let rewritten = with_stroke(bytes, 1.9);
            assert_ne!(
                rewritten.as_ptr(),
                bytes.as_ptr(),
                "{name} must produce a new buffer when rewriting stroke-width"
            );
            let rewritten_text = std::str::from_utf8(rewritten)
                .unwrap_or_else(|_| panic!("{name} rewritten SVG must be valid UTF-8"));
            assert!(
                rewritten_text.contains("stroke-width=\"1.9\""),
                "{name} rewritten buffer must carry stroke-width=\"1.9\""
            );
            let cached = with_stroke(bytes, 1.9);
            assert!(
                std::ptr::eq(cached.as_ptr(), rewritten.as_ptr()),
                "{name} repeated with_stroke call must return the interned pointer"
            );
        }
    }
}
