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

pub const ALIGN_BOTTOM: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.5\" stroke-linecap=\"round\" stroke-linejoin=\"round\"><line x1=\"3.5\" y1=\"20.5\" x2=\"20.5\" y2=\"20.5\"/><rect x=\"6\" y=\"4\" width=\"4.2\" height=\"13.5\" rx=\"1\" fill=\"#ffffff\" stroke=\"none\"/><rect x=\"13.8\" y=\"8.5\" width=\"4.2\" height=\"9\" rx=\"1\"/></svg>";

pub const ALIGN_H: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.5\" stroke-linecap=\"round\" stroke-linejoin=\"round\"><line x1=\"12\" y1=\"3.5\" x2=\"12\" y2=\"20.5\"/><rect x=\"4.5\" y=\"6\" width=\"15\" height=\"4.2\" rx=\"1\" fill=\"#ffffff\" stroke=\"none\"/><rect x=\"7.2\" y=\"13.8\" width=\"9.6\" height=\"4.2\" rx=\"1\"/></svg>";

pub const ALIGN_LEFT: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.5\" stroke-linecap=\"round\" stroke-linejoin=\"round\"><line x1=\"3.5\" y1=\"3.5\" x2=\"3.5\" y2=\"20.5\"/><rect x=\"6.5\" y=\"6\" width=\"13.5\" height=\"4.2\" rx=\"1\" fill=\"#ffffff\" stroke=\"none\"/><rect x=\"6.5\" y=\"13.8\" width=\"9\" height=\"4.2\" rx=\"1\"/></svg>";

pub const ALIGN_RIGHT: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.5\" stroke-linecap=\"round\" stroke-linejoin=\"round\"><line x1=\"20.5\" y1=\"3.5\" x2=\"20.5\" y2=\"20.5\"/><rect x=\"4\" y=\"6\" width=\"13.5\" height=\"4.2\" rx=\"1\" fill=\"#ffffff\" stroke=\"none\"/><rect x=\"8.5\" y=\"13.8\" width=\"9\" height=\"4.2\" rx=\"1\"/></svg>";

pub const ALIGN_TEXT_CENTER: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.75\" stroke-linecap=\"round\" stroke-linejoin=\"round\"><rect x=\"3.5\" y=\"5.4\" width=\"17\" height=\"2.4\" rx=\"0.9\" fill=\"#ffffff\" stroke=\"none\"/><line x1=\"6.8\" y1=\"12.2\" x2=\"17.2\" y2=\"12.2\"/><line x1=\"4.8\" y1=\"17.8\" x2=\"19.2\" y2=\"17.8\"/></svg>";

pub const ALIGN_TEXT_LEFT: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.75\" stroke-linecap=\"round\" stroke-linejoin=\"round\"><rect x=\"3.5\" y=\"5.4\" width=\"17\" height=\"2.4\" rx=\"0.9\" fill=\"#ffffff\" stroke=\"none\"/><line x1=\"4.2\" y1=\"12.2\" x2=\"14.5\" y2=\"12.2\"/><line x1=\"4.2\" y1=\"17.8\" x2=\"18.2\" y2=\"17.8\"/></svg>";

pub const ALIGN_TEXT_RIGHT: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.75\" stroke-linecap=\"round\" stroke-linejoin=\"round\"><rect x=\"3.5\" y=\"5.4\" width=\"17\" height=\"2.4\" rx=\"0.9\" fill=\"#ffffff\" stroke=\"none\"/><line x1=\"9.5\" y1=\"12.2\" x2=\"19.8\" y2=\"12.2\"/><line x1=\"5.8\" y1=\"17.8\" x2=\"19.8\" y2=\"17.8\"/></svg>";

pub const ALIGN_TOP: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.5\" stroke-linecap=\"round\" stroke-linejoin=\"round\"><line x1=\"3.5\" y1=\"3.5\" x2=\"20.5\" y2=\"3.5\"/><rect x=\"6\" y=\"6.5\" width=\"4.2\" height=\"13.5\" rx=\"1\" fill=\"#ffffff\" stroke=\"none\"/><rect x=\"13.8\" y=\"6.5\" width=\"4.2\" height=\"9\" rx=\"1\"/></svg>";

pub const ALIGN_V: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.5\" stroke-linecap=\"round\" stroke-linejoin=\"round\"><line x1=\"3.5\" y1=\"12\" x2=\"20.5\" y2=\"12\"/><rect x=\"6\" y=\"4.5\" width=\"4.2\" height=\"15\" rx=\"1\" fill=\"#ffffff\" stroke=\"none\"/><rect x=\"13.8\" y=\"7.2\" width=\"4.2\" height=\"9.6\" rx=\"1\"/></svg>";

pub const APERTURE: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.75\" stroke-linecap=\"round\" stroke-linejoin=\"round\"><circle cx=\"12\" cy=\"12\" r=\"8.5\"/><line x1=\"15.20\" y1=\"12.00\" x2=\"10.38\" y2=\"20.34\"/><line x1=\"13.60\" y1=\"14.77\" x2=\"3.96\" y2=\"14.77\"/><line x1=\"10.40\" y1=\"14.77\" x2=\"5.58\" y2=\"6.43\"/><line x1=\"8.80\" y1=\"12.00\" x2=\"13.62\" y2=\"3.66\"/><line x1=\"10.40\" y1=\"9.23\" x2=\"20.04\" y2=\"9.23\"/><line x1=\"13.60\" y1=\"9.23\" x2=\"18.42\" y2=\"17.57\"/></svg>";

pub const BRUSH: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.6\" stroke-linecap=\"round\" stroke-linejoin=\"round\"><path d=\"M10.8 10.23L17.44 4.43Q19.64 4.36 19.57 6.56L13.77 13.2Z\"/><line x1=\"9.38\" y1=\"11.08\" x2=\"12.92\" y2=\"14.62\"/><path d=\"M8.54 11.79C5.64 12.42 3.87 15.46 4.5 19.78C7.62 20.34 11.15 18.51 12.21 15.46Z\" fill=\"#ffffff\" stroke=\"none\"/></svg>";

pub const CHECK: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"2.5\" stroke-linecap=\"round\" stroke-linejoin=\"round\"><polyline points=\"4.5 12.5 9.5 17.5 19.5 7\"/></svg>";

pub const CHEVRON_DOWN: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.75\" stroke-linecap=\"round\" stroke-linejoin=\"round\"><polyline points=\"6.5 9.5 12 15 17.5 9.5\"/></svg>";

pub const CHEVRON_RIGHT: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.75\" stroke-linecap=\"round\" stroke-linejoin=\"round\"><polyline points=\"9.5 6.5 15 12 9.5 17.5\"/></svg>";

pub const CHEVRON_UP: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.75\" stroke-linecap=\"round\" stroke-linejoin=\"round\"><polyline points=\"6.5 14.5 12 9 17.5 14.5\"/></svg>";

pub const CIRCLE: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.75\" stroke-linecap=\"round\" stroke-linejoin=\"round\"><circle cx=\"12\" cy=\"12\" r=\"8\"/><circle cx=\"12\" cy=\"12\" r=\"1.7\" fill=\"#ffffff\" stroke=\"none\"/></svg>";

pub const CIRCLE_DASHED: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.6\" stroke-linecap=\"round\" stroke-linejoin=\"round\"><path d=\"M19.17 14.19A7.5 7.5 0 0 1 18.07 16.41\"/><path d=\"M16.41 18.07A7.5 7.5 0 0 1 14.19 19.17\"/><path d=\"M9.81 19.17A7.5 7.5 0 0 1 7.59 18.07\"/><path d=\"M5.93 16.41A7.5 7.5 0 0 1 4.83 14.19\"/><path d=\"M4.83 9.81A7.5 7.5 0 0 1 5.93 7.59\"/><path d=\"M7.59 5.93A7.5 7.5 0 0 1 9.81 4.83\"/><path d=\"M14.19 4.83A7.5 7.5 0 0 1 16.41 5.93\"/><path d=\"M18.07 7.59A7.5 7.5 0 0 1 19.17 9.81\"/><circle cx=\"19.5\" cy=\"12\" r=\"1.35\" fill=\"#ffffff\" stroke=\"none\"/><circle cx=\"12\" cy=\"19.5\" r=\"1.35\" fill=\"#ffffff\" stroke=\"none\"/><circle cx=\"4.5\" cy=\"12\" r=\"1.35\" fill=\"#ffffff\" stroke=\"none\"/><circle cx=\"12\" cy=\"4.5\" r=\"1.35\" fill=\"#ffffff\" stroke=\"none\"/></svg>";

pub const COLUMNS: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.75\" stroke-linecap=\"round\" stroke-linejoin=\"round\"><rect x=\"3.5\" y=\"4.5\" width=\"17\" height=\"15\" rx=\"1.5\"/><line x1=\"12\" y1=\"4.5\" x2=\"12\" y2=\"19.5\"/></svg>";

pub const COPY: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.75\" stroke-linecap=\"round\" stroke-linejoin=\"round\"><rect x=\"9\" y=\"9\" width=\"11\" height=\"11\" rx=\"1\"/><path d=\"M5.5 15.5H5a1 1 0 0 1-1-1V5a1 1 0 0 1 1-1h9.5a1 1 0 0 1 1 1v.5\"/></svg>";

pub const CROP: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.6\" stroke-linecap=\"round\" stroke-linejoin=\"round\"><path d=\"M6.5 3.5V16a1.5 1.5 0 0 0 1.5 1.5H20.5\"/><path d=\"M3.5 6.5H16a1.5 1.5 0 0 1 1.5 1.5V20.5\"/><rect x=\"5.1\" y=\"16.1\" width=\"2.8\" height=\"2.8\" rx=\"0.6\" fill=\"#ffffff\" stroke=\"none\"/><rect x=\"16.1\" y=\"5.1\" width=\"2.8\" height=\"2.8\" rx=\"0.6\" fill=\"#ffffff\" stroke=\"none\"/></svg>";

pub const CURSOR: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.6\" stroke-linecap=\"round\" stroke-linejoin=\"round\"><polygon points=\"5.5,3.8 5.5,19.4 9.7,15.3 13.1,20.5 15.5,19.3 12.1,14.1 18.4,14.1\"/><polygon points=\"7.5,7.6 7.5,14.3 12.9,11.8\" fill=\"#ffffff\" stroke=\"none\"/></svg>";

pub const DISTRIBUTE_H: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.75\" stroke-linecap=\"round\" stroke-linejoin=\"round\"><line x1=\"3.5\" y1=\"4\" x2=\"3.5\" y2=\"20\"/><line x1=\"20.5\" y1=\"4\" x2=\"20.5\" y2=\"20\"/><rect x=\"9.5\" y=\"5.5\" width=\"5\" height=\"13\" rx=\"1\" fill=\"#ffffff\" stroke=\"none\"/></svg>";

pub const DISTRIBUTE_V: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.75\" stroke-linecap=\"round\" stroke-linejoin=\"round\"><line x1=\"4\" y1=\"3.5\" x2=\"20\" y2=\"3.5\"/><line x1=\"4\" y1=\"20.5\" x2=\"20\" y2=\"20.5\"/><rect x=\"5.5\" y=\"9.5\" width=\"13\" height=\"5\" rx=\"1\" fill=\"#ffffff\" stroke=\"none\"/></svg>";

pub const ERASER: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.6\" stroke-linecap=\"round\" stroke-linejoin=\"round\"><polygon points=\"14.16,3.29 8.5,8.95 13.45,13.9 19.11,8.24\"/><polygon points=\"8.15,8.6 4.05,12.7 4.05,14.82 7.58,18.35 9.7,18.35 13.8,14.25\" fill=\"#ffffff\" stroke=\"none\"/><line x1=\"9.8\" y1=\"20\" x2=\"20.2\" y2=\"20\"/></svg>";

pub const EYE: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.75\" stroke-linecap=\"round\" stroke-linejoin=\"round\"><path d=\"M3 12c2.2-4.2 5.4-6.2 9-6.2s6.8 2 9 6.2c-2.2 4.2-5.4 6.2-9 6.2S5.2 16.2 3 12Z\"/><circle cx=\"12\" cy=\"12\" r=\"2.8\" fill=\"#ffffff\" stroke=\"none\"/></svg>";

pub const FILE_TEXT: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.75\" stroke-linecap=\"round\" stroke-linejoin=\"round\"><path d=\"M14 3H6a1 1 0 0 0-1 1v16a1 1 0 0 0 1 1h12a1 1 0 0 0 1-1V8l-5-5z\"/><polyline points=\"14 3 14 8 19 8\"/><line x1=\"8.5\" y1=\"11.5\" x2=\"12\" y2=\"11.5\"/><line x1=\"8.5\" y1=\"14.5\" x2=\"15.5\" y2=\"14.5\"/><line x1=\"8.5\" y1=\"17.5\" x2=\"15.5\" y2=\"17.5\"/></svg>";

pub const FLIP_H: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.5\" stroke-linecap=\"round\" stroke-linejoin=\"round\"><line x1=\"12\" y1=\"3.5\" x2=\"12\" y2=\"6.2\"/><line x1=\"12\" y1=\"10.2\" x2=\"12\" y2=\"13.8\"/><line x1=\"12\" y1=\"17.8\" x2=\"12\" y2=\"20.5\"/><polygon points=\"9.2,5.5 9.2,18.5 3.4,12\" fill=\"#ffffff\" stroke=\"none\"/><polygon points=\"14.8,5.5 14.8,18.5 20.6,12\"/></svg>";

pub const FLIP_V: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.5\" stroke-linecap=\"round\" stroke-linejoin=\"round\"><line x1=\"3.5\" y1=\"12\" x2=\"6.2\" y2=\"12\"/><line x1=\"10.2\" y1=\"12\" x2=\"13.8\" y2=\"12\"/><line x1=\"17.8\" y1=\"12\" x2=\"20.5\" y2=\"12\"/><polygon points=\"5.5,9.2 18.5,9.2 12,3.4\" fill=\"#ffffff\" stroke=\"none\"/><polygon points=\"5.5,14.8 18.5,14.8 12,20.6\"/></svg>";

pub const FOLDER_PLUS: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.75\" stroke-linecap=\"round\" stroke-linejoin=\"round\"><path d=\"M3.5 18.5a1 1 0 0 0 1 1h15a1 1 0 0 0 1-1V8.5a1 1 0 0 0-1-1h-7l-2-3h-6a1 1 0 0 0-1 1v13z\"/><line x1=\"12\" y1=\"11\" x2=\"12\" y2=\"16\"/><line x1=\"9.5\" y1=\"13.5\" x2=\"14.5\" y2=\"13.5\"/></svg>";

/// Fill-based GitHub mark for the About dialog (no `stroke-width`).
pub const GITHUB: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"#ffffff\"> <path fill-rule=\"evenodd\" clip-rule=\"evenodd\" d=\"M12 2C6.477 2 2 6.484 2 12.017c0 4.425 2.865 8.18 6.839 9.504.5.092.682-.217.682-.483 0-.237-.008-.868-.013-1.703-2.782.605-3.369-1.343-3.369-1.343-.454-1.158-1.11-1.466-1.11-1.466-.908-.62.069-.608.069-.608 1.003.07 1.53 1.032 1.53 1.032.892 1.53 2.341 1.088 2.91.832.092-.647.35-1.088.636-1.338-2.22-.253-4.555-1.113-4.555-4.951 0-1.093.39-1.988 1.029-2.688-.103-.253-.446-1.272.098-2.65 0 0 .84-.27 2.75 1.026A9.564 9.564 0 0112 6.844c.85.004 1.705.115 2.504.337 1.909-1.296 2.747-1.027 2.747-1.027.546 1.379.202 2.398.1 2.651.64.7 1.028 1.595 1.028 2.688 0 3.848-2.339 4.695-4.566 4.943.359.309.678.92.678 1.855 0 1.338-.012 2.419-.012 2.747 0 .268.18.58.688.482A10.019 10.019 0 0022 12.017C22 6.484 17.522 2 12 2z\" /> </svg>";

pub const GLOBE: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.75\" stroke-linecap=\"round\" stroke-linejoin=\"round\"><circle cx=\"12\" cy=\"12\" r=\"8.5\"/><line x1=\"3.5\" y1=\"12\" x2=\"20.5\" y2=\"12\"/><line x1=\"12\" y1=\"3.5\" x2=\"12\" y2=\"20.5\"/><path d=\"M12 3.5a3.8 8.5 0 0 0 0 17\"/><path d=\"M12 3.5a3.8 8.5 0 0 1 0 17\"/></svg>";

pub const GRID_3: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.75\" stroke-linecap=\"round\" stroke-linejoin=\"round\"><rect x=\"3.5\" y=\"3.5\" width=\"17\" height=\"17\" rx=\"1\"/><line x1=\"9.2\" y1=\"3.5\" x2=\"9.2\" y2=\"20.5\"/><line x1=\"14.8\" y1=\"3.5\" x2=\"14.8\" y2=\"20.5\"/><line x1=\"3.5\" y1=\"9.2\" x2=\"20.5\" y2=\"9.2\"/><line x1=\"3.5\" y1=\"14.8\" x2=\"20.5\" y2=\"14.8\"/><rect x=\"9.2\" y=\"9.2\" width=\"5.6\" height=\"5.6\" fill=\"#ffffff\" stroke=\"none\"/></svg>";

pub const HISTORY: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.5\" stroke-linecap=\"round\" stroke-linejoin=\"round\"><path d=\"M7.2 5.85A7.8 7.8 0 1 1 5.25 15.9\"/><polygon points=\"4.58,9.59 6.49,3.18 9.24,7.59\" fill=\"#ffffff\" stroke=\"none\"/><polyline points=\"12,7.2 12,12 15.2,14\"/><circle cx=\"12\" cy=\"12\" r=\"1.2\" fill=\"#ffffff\" stroke=\"none\"/></svg>";

pub const IMAGE: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.5\" stroke-linecap=\"round\" stroke-linejoin=\"round\"><rect x=\"3.5\" y=\"4\" width=\"17\" height=\"16\" rx=\"1.5\"/><circle cx=\"8.4\" cy=\"8.9\" r=\"1.6\" fill=\"#ffffff\" stroke=\"none\"/><polyline points=\"12.2,16.8 15.8,12.1 20.1,17.4\"/><polygon points=\"3.5,19.8 9.4,12.6 15.1,19.8\" fill=\"#ffffff\" stroke=\"none\"/></svg>";

pub const IMAGE_PLUS: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.5\" stroke-linecap=\"round\" stroke-linejoin=\"round\"><path d=\"M12.8 4H5A1.5 1.5 0 0 0 3.5 5.5v13A1.5 1.5 0 0 0 5 20h14a1.5 1.5 0 0 0 1.5-1.5v-7.2\"/><line x1=\"18.2\" y1=\"3.2\" x2=\"18.2\" y2=\"8.4\"/><line x1=\"15.6\" y1=\"5.8\" x2=\"20.8\" y2=\"5.8\"/><circle cx=\"8.4\" cy=\"8.9\" r=\"1.6\" fill=\"#ffffff\" stroke=\"none\"/><polyline points=\"12.2,16.8 15.8,12.1 20.1,17.4\"/><polygon points=\"3.5,19.8 9.4,12.6 15.1,19.8\" fill=\"#ffffff\" stroke=\"none\"/></svg>";

pub const LAYERS: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.75\" stroke-linecap=\"round\" stroke-linejoin=\"round\"><polygon points=\"12,3.4 20.6,7.6 12,11.8 3.4,7.6\" fill=\"#ffffff\" stroke=\"none\"/><polyline points=\"3.6,12.2 12,16.3 20.4,12.2\"/><polyline points=\"3.6,16.4 12,20.5 20.4,16.4\"/></svg>";

pub const LINK: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.75\" stroke-linecap=\"round\" stroke-linejoin=\"round\"><path d=\"M11.01 8.75L15.25 4.5C17.16 2.6 21.4 6.84 19.5 8.75L15.25 12.99\"/><path d=\"M8.75 11.01L4.5 15.25C2.6 17.16 6.84 21.4 8.75 19.5L12.99 15.25\"/><polygon points=\"13.24,8.71 8.71,13.24 10.76,15.29 15.29,10.76\" fill=\"#ffffff\" stroke=\"none\"/></svg>";

pub const LOCK: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.5\" stroke-linecap=\"round\" stroke-linejoin=\"round\"><rect x=\"4.8\" y=\"10.8\" width=\"14.4\" height=\"9.7\" rx=\"1.5\"/><path d=\"M8.2 10.8V7.6a3.8 3.8 0 0 1 7.6 0v3.2\"/><circle cx=\"12\" cy=\"14.8\" r=\"1.5\" fill=\"#ffffff\" stroke=\"none\"/><rect x=\"11.2\" y=\"15.4\" width=\"1.6\" height=\"2.6\" rx=\"0.5\" fill=\"#ffffff\" stroke=\"none\"/></svg>";

/// Shared project logo asset for title bar and dialog chrome.
pub const LOGO: &[u8] = include_bytes!("../../../logo.svg");

pub const MAXIMIZE: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.75\" stroke-linecap=\"round\" stroke-linejoin=\"round\"><polyline points=\"14.5 4.5 19.5 4.5 19.5 9.5\"/><line x1=\"19.5\" y1=\"4.5\" x2=\"14\" y2=\"10\"/><polyline points=\"9.5 19.5 4.5 19.5 4.5 14.5\"/><line x1=\"4.5\" y1=\"19.5\" x2=\"10\" y2=\"14\"/></svg>";

pub const MINUS: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.75\" stroke-linecap=\"round\" stroke-linejoin=\"round\"><line x1=\"5\" y1=\"12\" x2=\"19\" y2=\"12\"/></svg>";

pub const MORE: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.5\" stroke-linecap=\"round\" stroke-linejoin=\"round\"><circle cx=\"5.5\" cy=\"12\" r=\"1.5\" fill=\"#ffffff\" stroke=\"none\"/><circle cx=\"12\" cy=\"12\" r=\"1.5\" fill=\"#ffffff\" stroke=\"none\"/><circle cx=\"18.5\" cy=\"12\" r=\"1.5\" fill=\"#ffffff\" stroke=\"none\"/></svg>";

pub const MOVE: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.75\" stroke-linecap=\"round\" stroke-linejoin=\"round\"><line x1=\"12\" y1=\"6\" x2=\"12\" y2=\"18\"/><line x1=\"6\" y1=\"12\" x2=\"18\" y2=\"12\"/><polygon points=\"12,2.8 9.2,6.8 14.8,6.8\" fill=\"#ffffff\" stroke=\"none\"/><polygon points=\"12,21.2 9.2,17.2 14.8,17.2\" fill=\"#ffffff\" stroke=\"none\"/><polygon points=\"2.8,12 6.8,9.2 6.8,14.8\" fill=\"#ffffff\" stroke=\"none\"/><polygon points=\"21.2,12 17.2,9.2 17.2,14.8\" fill=\"#ffffff\" stroke=\"none\"/></svg>";

pub const PAINT_BUCKET: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.6\" stroke-linecap=\"round\" stroke-linejoin=\"round\"><path d=\"M10.2 4.6a2.4 2.4 0 0 0-1.4 4.3\"/><path d=\"M11.6 5.2l5.6 5.6a1.4 1.4 0 0 1 0 2l-6.1 6.1a1.5 1.5 0 0 1-2.1 0L3.9 13.8a1.5 1.5 0 0 1 0-2.1l6.1-6.1\"/><line x1=\"3.8\" y1=\"12.6\" x2=\"17\" y2=\"12.6\"/><path d=\"M18.6 14.3c1.2 1.8 2 3 2 4a2 2 0 1 1-4 0c0-1 0.8-2.2 2-4Z\" fill=\"#ffffff\" stroke=\"none\"/></svg>";

pub const PALETTE: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.75\" stroke-linecap=\"round\" stroke-linejoin=\"round\"><path d=\"M12 3.4a8.6 8.6 0 1 0 0 17.2h1.2a2.1 2.1 0 0 0 1.6-3.4l-0.4-0.5a1.9 1.9 0 0 1 1.5-3.1h2.2a2.5 2.5 0 0 0 2.5-2.5A8.6 8.6 0 0 0 12 3.4Z\"/><circle cx=\"7.4\" cy=\"11.4\" r=\"1.3\" fill=\"#ffffff\" stroke=\"none\"/><circle cx=\"9.6\" cy=\"7.5\" r=\"1.3\" fill=\"#ffffff\" stroke=\"none\"/><circle cx=\"14.2\" cy=\"7.2\" r=\"1.3\" fill=\"#ffffff\" stroke=\"none\"/><circle cx=\"8.6\" cy=\"15.7\" r=\"1.3\" fill=\"#ffffff\" stroke=\"none\"/></svg>";

pub const PANEL_RIGHT_CLOSE: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.75\" stroke-linecap=\"round\" stroke-linejoin=\"round\"><rect x=\"3.5\" y=\"4.5\" width=\"17\" height=\"15\" rx=\"1.5\"/><line x1=\"15\" y1=\"4.5\" x2=\"15\" y2=\"19.5\"/><polyline points=\"8 9.5 10.5 12 8 14.5\"/></svg>";

pub const PANEL_RIGHT_OPEN: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.75\" stroke-linecap=\"round\" stroke-linejoin=\"round\"><rect x=\"3.5\" y=\"4.5\" width=\"17\" height=\"15\" rx=\"1.5\"/><line x1=\"15\" y1=\"4.5\" x2=\"15\" y2=\"19.5\"/><polyline points=\"10.5 9.5 8 12 10.5 14.5\"/></svg>";

pub const PIPETTE: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.6\" stroke-linecap=\"round\" stroke-linejoin=\"round\"><path d=\"M11.08 9.95L6.13 14.9L5.71 16.45L4.5 19.5L7.55 18.29L9.1 17.87L14.05 12.92\"/><line x1=\"7.69\" y1=\"14.05\" x2=\"9.95\" y2=\"16.31\"/><line x1=\"9.95\" y1=\"8.54\" x2=\"15.46\" y2=\"14.05\"/><path d=\"M11.29 8.75C14.26 4.93 17.66 3.23 19.21 4.79C20.77 6.34 19.07 9.74 15.25 12.71Z\" fill=\"#ffffff\" stroke=\"none\"/></svg>";

pub const PLUS: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.75\" stroke-linecap=\"round\" stroke-linejoin=\"round\"><line x1=\"12\" y1=\"5\" x2=\"12\" y2=\"19\"/><line x1=\"5\" y1=\"12\" x2=\"19\" y2=\"12\"/></svg>";

pub const RECTANGLE: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.6\" stroke-linecap=\"round\" stroke-linejoin=\"round\"><rect x=\"3\" y=\"6\" width=\"18\" height=\"12\" rx=\"1.5\"/><circle cx=\"4.6\" cy=\"7.6\" r=\"1.05\" fill=\"#ffffff\" stroke=\"none\"/><circle cx=\"19.4\" cy=\"7.6\" r=\"1.05\" fill=\"#ffffff\" stroke=\"none\"/><circle cx=\"4.6\" cy=\"16.4\" r=\"1.05\" fill=\"#ffffff\" stroke=\"none\"/><circle cx=\"19.4\" cy=\"16.4\" r=\"1.05\" fill=\"#ffffff\" stroke=\"none\"/></svg>";

pub const REDO: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.75\" stroke-linecap=\"round\" stroke-linejoin=\"round\"><polyline points=\"15.5 5.5 19.5 9.5 15.5 13.5\"/><path d=\"M19.5 9.5h-10a4.5 4.5 0 0 0 0 9H14\"/></svg>";

pub const SHAPE_LINE: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.75\" stroke-linecap=\"round\" stroke-linejoin=\"round\"><line x1=\"4.5\" y1=\"19.5\" x2=\"19.5\" y2=\"4.5\"/></svg>";

pub const SHAPE_TRIANGLE: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.6\" stroke-linecap=\"round\" stroke-linejoin=\"round\"><path d=\"M12 4.5 20 19.5H4Z\"/></svg>";

pub const SHAPE_STAR: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.6\" stroke-linecap=\"round\" stroke-linejoin=\"round\"><path d=\"M12 3.5l2.6 5.4 5.9.8-4.3 4.1 1 5.9-5.2-2.8-5.2 2.8 1-5.9L3.5 9.7l5.9-.8z\"/></svg>";

pub const SHAPE_HEART: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.6\" stroke-linecap=\"round\" stroke-linejoin=\"round\"><path d=\"M12 20.5C9.5 18.6 4 14.6 4 9.8 4 6.8 6.3 4.5 9.2 4.5c1.4 0 2.6.7 2.8 1.8.2-1.1 1.4-1.8 2.8-1.8 2.9 0 5.2 2.3 5.2 5.3 0 4.8-5.5 8.8-8 10.7z\"/></svg>";

pub const SHAPE_DIAMOND: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.6\" stroke-linecap=\"round\" stroke-linejoin=\"round\"><path d=\"M12 3.5 20.5 12 12 20.5 3.5 12Z\"/></svg>";

pub const SHAPE_BUBBLE: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.6\" stroke-linecap=\"round\" stroke-linejoin=\"round\"><path d=\"M4 5h16v10.5H9l-5 4z\"/></svg>";

pub const SHAPE_HEXAGON: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.6\" stroke-linecap=\"round\" stroke-linejoin=\"round\"><path d=\"M8.2 4.5h7.6L20 12l-4.2 7.5H8.2L4 12z\"/></svg>";

pub const SHAPE_ARROW: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.6\" stroke-linecap=\"round\" stroke-linejoin=\"round\"><path d=\"M4 12h13\"/><path d=\"M12.5 6.5 18 12l-5.5 5.5\"/></svg>";

pub const ROTATE: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.75\" stroke-linecap=\"round\" stroke-linejoin=\"round\"><path d=\"M5.05 9.47A7.4 7.4 0 0 1 18.13 7.86\"/><path d=\"M18.95 14.53A7.4 7.4 0 0 1 5.87 16.14\"/><polygon points=\"19.36,11.23 19.09,4.66 15.2,8.69\" fill=\"#ffffff\" stroke=\"none\"/><polygon points=\"4.64,12.77 4.91,19.34 8.8,15.31\" fill=\"#ffffff\" stroke=\"none\"/><circle cx=\"12\" cy=\"12\" r=\"1.6\" fill=\"#ffffff\" stroke=\"none\"/></svg>";

pub const ROTATE_CCW: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.5\" stroke-linecap=\"round\" stroke-linejoin=\"round\"><path d=\"M7.76 5.94A7.4 7.4 0 1 1 5.94 16.24\"/><polygon points=\"5.14,9.23 7.32,2.82 9.96,7.99\" fill=\"#ffffff\" stroke=\"none\"/><circle cx=\"12\" cy=\"12\" r=\"1.45\" fill=\"#ffffff\" stroke=\"none\"/></svg>";

pub const ROTATE_CW: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.5\" stroke-linecap=\"round\" stroke-linejoin=\"round\"><path d=\"M18.06 16.24A7.4 7.4 0 1 1 16.24 5.94\"/><polygon points=\"18.86,9.23 16.68,2.82 14.04,7.99\" fill=\"#ffffff\" stroke=\"none\"/><circle cx=\"12\" cy=\"12\" r=\"1.45\" fill=\"#ffffff\" stroke=\"none\"/></svg>";

pub const SLICE: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.5\" stroke-linecap=\"round\" stroke-linejoin=\"round\"><polygon points=\"17.44,3.59 11.15,9.45 10.3,11.43 12.99,14.12 14.55,12.85 20.2,6.34\" fill=\"#ffffff\" stroke=\"none\"/><line x1=\"9.17\" y1=\"10.87\" x2=\"13.13\" y2=\"14.83\"/><polygon points=\"9.31,12.14 3.37,18.93 9.17,17.94 12.07,14.9\"/><line x1=\"9.5\" y1=\"20.2\" x2=\"14.5\" y2=\"20.2\"/></svg>";

pub const SLIDERS: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.75\" stroke-linecap=\"round\" stroke-linejoin=\"round\"><line x1=\"5.5\" y1=\"3.5\" x2=\"5.5\" y2=\"5.6\"/><line x1=\"5.5\" y1=\"10.8\" x2=\"5.5\" y2=\"20.5\"/><rect x=\"3.4\" y=\"6.6\" width=\"4.2\" height=\"3.2\" rx=\"0.8\" fill=\"#ffffff\" stroke=\"none\"/><line x1=\"12\" y1=\"3.5\" x2=\"12\" y2=\"12.6\"/><line x1=\"12\" y1=\"17.8\" x2=\"12\" y2=\"20.5\"/><rect x=\"9.9\" y=\"13.6\" width=\"4.2\" height=\"3.2\" rx=\"0.8\" fill=\"#ffffff\" stroke=\"none\"/><line x1=\"18.5\" y1=\"3.5\" x2=\"18.5\" y2=\"7.6\"/><line x1=\"18.5\" y1=\"12.8\" x2=\"18.5\" y2=\"20.5\"/><rect x=\"16.4\" y=\"8.6\" width=\"4.2\" height=\"3.2\" rx=\"0.8\" fill=\"#ffffff\" stroke=\"none\"/></svg>";

pub const SMARTPHONE: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.75\" stroke-linecap=\"round\" stroke-linejoin=\"round\"><rect x=\"6\" y=\"3\" width=\"12\" height=\"18\" rx=\"1.5\"/><line x1=\"10.5\" y1=\"17.5\" x2=\"13.5\" y2=\"17.5\"/></svg>";

pub const SPARKLES: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.5\" stroke-linecap=\"round\" stroke-linejoin=\"round\"><path d=\"M10.4 7l1.8 4.4 4.4 1.8-4.4 1.8-1.8 4.4-1.8-4.4L4.2 13.2l4.4-1.8Z\"/><polygon points=\"10.4,11 12.6,13.2 10.4,15.4 8.2,13.2\" fill=\"#ffffff\" stroke=\"none\"/><line x1=\"18.2\" y1=\"3.8\" x2=\"18.2\" y2=\"8.4\"/><line x1=\"15.9\" y1=\"6.1\" x2=\"20.5\" y2=\"6.1\"/><line x1=\"5.2\" y1=\"3.8\" x2=\"5.2\" y2=\"6.8\"/><line x1=\"3.7\" y1=\"5.3\" x2=\"6.7\" y2=\"5.3\"/></svg>";

pub const SPLINE: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.75\" stroke-linecap=\"round\" stroke-linejoin=\"round\"><polyline points=\"4,3.5 4,20 20.5,20\"/><path d=\"M5.6 18.2C10.2 18.2 10 6.2 19.4 5.4\"/><circle cx=\"8.8\" cy=\"16.4\" r=\"1.75\" fill=\"#ffffff\" stroke=\"none\"/><circle cx=\"14.2\" cy=\"8.1\" r=\"1.75\" fill=\"#ffffff\" stroke=\"none\"/></svg>";

pub const SPLIT_H: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.75\" stroke-linecap=\"round\" stroke-linejoin=\"round\"><path d=\"M3.5 6.5h2.5a1 1 0 0 1 1 1v9a1 1 0 0 1-1 1H3.5\"/><path d=\"M20.5 6.5H18a1 1 0 0 0-1 1v9a1 1 0 0 0 1 1h2.5\"/><rect x=\"10.4\" y=\"4.2\" width=\"3.2\" height=\"15.6\" rx=\"1\" fill=\"#ffffff\" stroke=\"none\"/></svg>";

pub const SQUARE: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.75\" stroke-linecap=\"round\" stroke-linejoin=\"round\"><rect x=\"4\" y=\"4\" width=\"16\" height=\"16\" rx=\"1.5\"/><circle cx=\"4\" cy=\"4\" r=\"1.25\" fill=\"#ffffff\" stroke=\"none\"/><circle cx=\"20\" cy=\"4\" r=\"1.25\" fill=\"#ffffff\" stroke=\"none\"/><circle cx=\"4\" cy=\"20\" r=\"1.25\" fill=\"#ffffff\" stroke=\"none\"/><circle cx=\"20\" cy=\"20\" r=\"1.25\" fill=\"#ffffff\" stroke=\"none\"/></svg>";

pub const SQUARE_DASHED: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.6\" stroke-linecap=\"round\" stroke-linejoin=\"round\"><line x1=\"7.8\" y1=\"4.5\" x2=\"10.7\" y2=\"4.5\"/><line x1=\"13.3\" y1=\"4.5\" x2=\"16.2\" y2=\"4.5\"/><line x1=\"7.8\" y1=\"19.5\" x2=\"10.7\" y2=\"19.5\"/><line x1=\"13.3\" y1=\"19.5\" x2=\"16.2\" y2=\"19.5\"/><line x1=\"4.5\" y1=\"7.8\" x2=\"4.5\" y2=\"10.7\"/><line x1=\"4.5\" y1=\"13.3\" x2=\"4.5\" y2=\"16.2\"/><line x1=\"19.5\" y1=\"7.8\" x2=\"19.5\" y2=\"10.7\"/><line x1=\"19.5\" y1=\"13.3\" x2=\"19.5\" y2=\"16.2\"/><rect x=\"3.2\" y=\"3.2\" width=\"2.6\" height=\"2.6\" rx=\"0.6\" fill=\"#ffffff\" stroke=\"none\"/><rect x=\"18.2\" y=\"3.2\" width=\"2.6\" height=\"2.6\" rx=\"0.6\" fill=\"#ffffff\" stroke=\"none\"/><rect x=\"3.2\" y=\"18.2\" width=\"2.6\" height=\"2.6\" rx=\"0.6\" fill=\"#ffffff\" stroke=\"none\"/><rect x=\"18.2\" y=\"18.2\" width=\"2.6\" height=\"2.6\" rx=\"0.6\" fill=\"#ffffff\" stroke=\"none\"/></svg>";

pub const SUN: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.5\" stroke-linecap=\"round\" stroke-linejoin=\"round\"><circle cx=\"12\" cy=\"12\" r=\"3.9\" fill=\"#ffffff\" stroke=\"none\"/><line x1=\"18.4\" y1=\"12\" x2=\"21\" y2=\"12\"/><line x1=\"16.53\" y1=\"16.53\" x2=\"18.36\" y2=\"18.36\"/><line x1=\"12\" y1=\"18.4\" x2=\"12\" y2=\"21\"/><line x1=\"7.47\" y1=\"16.53\" x2=\"5.64\" y2=\"18.36\"/><line x1=\"5.6\" y1=\"12\" x2=\"3\" y2=\"12\"/><line x1=\"7.47\" y1=\"7.47\" x2=\"5.64\" y2=\"5.64\"/><line x1=\"12\" y1=\"5.6\" x2=\"12\" y2=\"3\"/><line x1=\"16.53\" y1=\"7.47\" x2=\"18.36\" y2=\"5.64\"/></svg>";

pub const SWAP: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.5\" stroke-linecap=\"round\" stroke-linejoin=\"round\"><line x1=\"19.5\" y1=\"7.5\" x2=\"4.5\" y2=\"7.5\"/><polyline points=\"8 4 4.5 7.5 8 11\"/><line x1=\"4.5\" y1=\"16.5\" x2=\"19.5\" y2=\"16.5\"/><polyline points=\"16 13 19.5 16.5 16 20\"/></svg>";

pub const SWATCH: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.6\" stroke-linecap=\"round\" stroke-linejoin=\"round\"><rect x=\"3.5\" y=\"4.5\" width=\"5.7\" height=\"15\" rx=\"1\" fill=\"#ffffff\" stroke=\"none\"/><rect x=\"9.2\" y=\"4.5\" width=\"5.6\" height=\"15\" fill=\"#ffffff\" fill-opacity=\"0.45\" stroke=\"none\"/><rect x=\"3.5\" y=\"4.5\" width=\"17\" height=\"15\" rx=\"1.5\"/></svg>";

pub const TRASH: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.5\" stroke-linecap=\"round\" stroke-linejoin=\"round\"><line x1=\"4\" y1=\"6.5\" x2=\"20\" y2=\"6.5\"/><path d=\"M9 6.5V4.5a1 1 0 0 1 1-1h4a1 1 0 0 1 1 1v2\"/><path d=\"M6 6.5l.9 12.6a1 1 0 0 0 1 .9h8.2a1 1 0 0 0 1-.9L18 6.5\"/><line x1=\"10\" y1=\"10.5\" x2=\"10.3\" y2=\"16.5\"/><line x1=\"14\" y1=\"10.5\" x2=\"13.7\" y2=\"16.5\"/></svg>";

pub const TYPE: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.6\" stroke-linecap=\"round\" stroke-linejoin=\"round\"><rect x=\"4.5\" y=\"4.4\" width=\"15\" height=\"2.4\" rx=\"0.8\" fill=\"#ffffff\" stroke=\"none\"/><line x1=\"5.2\" y1=\"6.8\" x2=\"5.2\" y2=\"8.8\"/><line x1=\"18.8\" y1=\"6.8\" x2=\"18.8\" y2=\"8.8\"/><line x1=\"12\" y1=\"6.8\" x2=\"12\" y2=\"18.4\"/><rect x=\"8.6\" y=\"18.1\" width=\"6.8\" height=\"1.9\" rx=\"0.6\" fill=\"#ffffff\" stroke=\"none\"/></svg>";

pub const UNDO: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.75\" stroke-linecap=\"round\" stroke-linejoin=\"round\"><polyline points=\"8.5 5.5 4.5 9.5 8.5 13.5\"/><path d=\"M4.5 9.5h10a4.5 4.5 0 0 1 0 9H10\"/></svg>";

pub const UNLINK: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.75\" stroke-linecap=\"round\" stroke-linejoin=\"round\"><path d=\"M12 7.9L15.18 4.72C17.03 2.87 21.13 6.97 19.28 8.82L16.1 12\"/><path d=\"M7.9 12L4.72 15.18C2.87 17.03 6.97 21.13 8.82 19.28L12 16.1\"/><line x1=\"9.03\" y1=\"7.9\" x2=\"7.47\" y2=\"6.34\"/><line x1=\"14.97\" y1=\"16.1\" x2=\"16.53\" y2=\"17.66\"/></svg>";

pub const UNLOCK: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.75\" stroke-linecap=\"round\" stroke-linejoin=\"round\"><rect x=\"4.8\" y=\"10.8\" width=\"14.4\" height=\"9.7\" rx=\"1.5\"/><path d=\"M8.2 10.8V7.4a3.8 3.8 0 0 1 7.4-1.1\"/><circle cx=\"12\" cy=\"14.8\" r=\"1.5\" fill=\"#ffffff\" stroke=\"none\"/><rect x=\"11.2\" y=\"15.4\" width=\"1.6\" height=\"2.6\" rx=\"0.5\" fill=\"#ffffff\" stroke=\"none\"/></svg>";

pub const X: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.75\" stroke-linecap=\"round\" stroke-linejoin=\"round\"><line x1=\"6\" y1=\"6\" x2=\"18\" y2=\"18\"/><line x1=\"18\" y1=\"6\" x2=\"6\" y2=\"18\"/></svg>";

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
        ("COLUMNS", COLUMNS),
        ("COPY", COPY),
        ("CROP", CROP),
        ("CURSOR", CURSOR),
        ("DISTRIBUTE_H", DISTRIBUTE_H),
        ("DISTRIBUTE_V", DISTRIBUTE_V),
        ("ERASER", ERASER),
        ("EYE", EYE),
        ("FILE_TEXT", FILE_TEXT),
        ("FLIP_H", FLIP_H),
        ("FLIP_V", FLIP_V),
        ("FOLDER_PLUS", FOLDER_PLUS),
        ("GLOBE", GLOBE),
        ("GRID_3", GRID_3),
        ("HISTORY", HISTORY),
        ("IMAGE", IMAGE),
        ("IMAGE_PLUS", IMAGE_PLUS),
        ("LAYERS", LAYERS),
        ("LINK", LINK),
        ("LOCK", LOCK),
        ("MAXIMIZE", MAXIMIZE),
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
        ("SHAPE_ARROW", SHAPE_ARROW),
        ("SHAPE_BUBBLE", SHAPE_BUBBLE),
        ("SHAPE_DIAMOND", SHAPE_DIAMOND),
        ("SHAPE_HEART", SHAPE_HEART),
        ("SHAPE_HEXAGON", SHAPE_HEXAGON),
        ("SHAPE_LINE", SHAPE_LINE),
        ("SHAPE_STAR", SHAPE_STAR),
        ("SHAPE_TRIANGLE", SHAPE_TRIANGLE),
        ("SLICE", SLICE),
        ("SLIDERS", SLIDERS),
        ("SMARTPHONE", SMARTPHONE),
        ("SPARKLES", SPARKLES),
        ("SPLINE", SPLINE),
        ("SPLIT_H", SPLIT_H),
        ("SQUARE", SQUARE),
        ("SQUARE_DASHED", SQUARE_DASHED),
        ("SUN", SUN),
        ("SWAP", SWAP),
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
        assert_eq!(NON_BRAND_ICONS.len(), 77, "expected all 77 non-brand icons");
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
