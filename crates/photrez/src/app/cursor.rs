use std::sync::Arc;

use gpui_kit::{
    ActiveCursor, CursorStyle, CustomCursorFrame, CustomCursorId, CustomCursorSpec, point, px, size,
};

use crate::input_policy::CursorPolicy;
use crate::state::ToolId;

pub(crate) const TOOL_EYEDROPPER: u8 = 0;
pub(crate) const TOOL_BUCKET: u8 = 1;
pub(crate) const TOOL_MOVE: u8 = 2;
pub(crate) const TOOL_CLONE: u8 = 3;
pub(crate) const TOOL_GRADIENT: u8 = 4;
pub(crate) const TOOL_OPEN_HAND: u8 = 5;
pub(crate) const TOOL_GRABBING: u8 = 6;
pub(crate) const BITMAP_TOOL_COUNT: usize = 7;
pub(crate) const ROTATE_DIRECTION_COUNT: usize = 16;

const RECORD_LEN: usize = 16_940;
const BITMAP_DIM: usize = 64;
const DIB_HEADER_LEN: usize = 40;
const XOR_LEN: usize = BITMAP_DIM * BITMAP_DIM * 4;
const ROTATE_RESOURCE_LEN: usize = ROTATE_DIRECTION_COUNT * RECORD_LEN;
const TOOL_RESOURCE_LEN: usize = BITMAP_TOOL_COUNT * RECORD_LEN;

const ROTATE_RESOURCE: &[u8] = include_bytes!("../../assets/cursors/rotate_directions.curres");
const TOOL_RESOURCE: &[u8] = include_bytes!("../../assets/cursors/tool_cursors.curres");

const _: () = assert!(ROTATE_RESOURCE.len() == ROTATE_RESOURCE_LEN);
const _: () = assert!(TOOL_RESOURCE.len() == TOOL_RESOURCE_LEN);

// Windows cursor base size is 32 px at 100% DPI; macOS and Linux default to 24 pt/px.
const LOGICAL_CURSOR_PX: f32 = if cfg!(windows) { 32.0 } else { 24.0 };

const DEFAULT_PAINTED_CURSOR_PX: f32 = 24.0;
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
const MIN_PAINTED_CURSOR_PX: f32 = 8.0;
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
const MAX_PAINTED_CURSOR_PX: f32 = 512.0;

const TOOL_FALLBACKS: [CursorStyle; BITMAP_TOOL_COUNT] = [
    CursorStyle::Crosshair,
    CursorStyle::Crosshair,
    CursorStyle::Arrow,
    CursorStyle::DragCopy,
    CursorStyle::Crosshair,
    CursorStyle::OpenHand,
    CursorStyle::ClosedHand,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CustomCursorRegistry {
    tools: [CustomCursorId; BITMAP_TOOL_COUNT],
    rotate: [CustomCursorId; ROTATE_DIRECTION_COUNT],
}

impl CustomCursorRegistry {
    pub(crate) fn register_all(cx: &gpui_kit::App) -> Option<Self> {
        let mut registered = Vec::with_capacity(BITMAP_TOOL_COUNT + ROTATE_DIRECTION_COUNT);

        let mut tool_ids = Vec::with_capacity(BITMAP_TOOL_COUNT);
        for (index, fallback) in TOOL_FALLBACKS.iter().copied().enumerate() {
            let record = &TOOL_RESOURCE[index * RECORD_LEN..(index + 1) * RECORD_LEN];
            let Some(spec) = decode_curres_record(record, LOGICAL_CURSOR_PX, fallback) else {
                unregister_partial(cx, &registered);
                return None;
            };
            let Ok(id) = cx.register_custom_cursor(spec) else {
                unregister_partial(cx, &registered);
                return None;
            };
            registered.push(id);
            tool_ids.push(id);
        }

        let mut rotate_ids = Vec::with_capacity(ROTATE_DIRECTION_COUNT);
        for index in 0..ROTATE_DIRECTION_COUNT {
            let record = &ROTATE_RESOURCE[index * RECORD_LEN..(index + 1) * RECORD_LEN];
            let Some(spec) =
                decode_curres_record(record, LOGICAL_CURSOR_PX, CursorStyle::Crosshair)
            else {
                unregister_partial(cx, &registered);
                return None;
            };
            let Ok(id) = cx.register_custom_cursor(spec) else {
                unregister_partial(cx, &registered);
                return None;
            };
            registered.push(id);
            rotate_ids.push(id);
        }

        let tools: [CustomCursorId; BITMAP_TOOL_COUNT] = tool_ids.try_into().ok()?;
        let rotate: [CustomCursorId; ROTATE_DIRECTION_COUNT] = rotate_ids.try_into().ok()?;
        Some(Self { tools, rotate })
    }

    pub(crate) fn tool_id(&self, index: u8) -> Option<CustomCursorId> {
        self.tools.get(usize::from(index)).copied()
    }

    pub(crate) fn rotate_id(&self, direction: u8) -> CustomCursorId {
        self.rotate[usize::from(direction % ROTATE_DIRECTION_COUNT as u8)]
    }
}

fn unregister_partial(cx: &gpui_kit::App, ids: &[CustomCursorId]) {
    for &id in ids {
        cx.unregister_custom_cursor(id);
    }
}

pub(crate) fn decode_curres_record(
    record: &[u8],
    logical_px: f32,
    fallback: CursorStyle,
) -> Option<CustomCursorSpec> {
    if record.len() != RECORD_LEN || !logical_px.is_finite() || logical_px <= 0.0 {
        return None;
    }
    let hot_x_raw = u16::from_le_bytes([record[0], record[1]]);
    let hot_y_raw = u16::from_le_bytes([record[2], record[3]]);
    let dib = &record[4..];
    let header_size = u32::from_le_bytes(dib[0..4].try_into().ok()?);
    let width = i32::from_le_bytes(dib[4..8].try_into().ok()?);
    let doubled_height = i32::from_le_bytes(dib[8..12].try_into().ok()?);
    let bit_count = u16::from_le_bytes(dib[14..16].try_into().ok()?);
    if header_size != DIB_HEADER_LEN as u32
        || width != BITMAP_DIM as i32
        || doubled_height != (BITMAP_DIM * 2) as i32
        || bit_count != 32
    {
        return None;
    }

    let xor = &dib[DIB_HEADER_LEN..DIB_HEADER_LEN + XOR_LEN];
    let row_stride = BITMAP_DIM * 4;
    let mut rgba = vec![0u8; XOR_LEN];
    for dest_row in 0..BITMAP_DIM {
        let source_row = BITMAP_DIM - 1 - dest_row;
        let source_slice = &xor[source_row * row_stride..(source_row + 1) * row_stride];
        let dest_slice = &mut rgba[dest_row * row_stride..(dest_row + 1) * row_stride];
        for (source_pixel, dest_pixel) in source_slice
            .as_chunks::<4>()
            .0
            .iter()
            .zip(dest_slice.as_chunks_mut::<4>().0.iter_mut())
        {
            dest_pixel[0] = source_pixel[2];
            dest_pixel[1] = source_pixel[1];
            dest_pixel[2] = source_pixel[0];
            dest_pixel[3] = source_pixel[3];
        }
    }

    let scale = logical_px / BITMAP_DIM as f32;
    let hotspot = point(
        px((f32::from(hot_x_raw) * scale).clamp(0.0, logical_px)),
        px((f32::from(hot_y_raw) * scale).clamp(0.0, logical_px)),
    );
    Some(CustomCursorSpec::new(
        size(px(logical_px), px(logical_px)),
        hotspot,
        CustomCursorFrame {
            width: BITMAP_DIM as u32,
            height: BITMAP_DIM as u32,
            rgba: Arc::from(rgba),
        },
        fallback,
    ))
}

pub(crate) fn resolve_active_cursor(
    registry: Option<&CustomCursorRegistry>,
    tool: ToolId,
    policy: CursorPolicy,
    rotate_direction: Option<u8>,
    hide_for_brush_ring: bool,
) -> ActiveCursor {
    match policy {
        CursorPolicy::OpenHand => {
            return registry
                .and_then(|cursors| cursors.tool_id(TOOL_OPEN_HAND))
                .map_or(
                    ActiveCursor::System(CursorStyle::OpenHand),
                    ActiveCursor::Custom,
                );
        }
        CursorPolicy::Grabbing => {
            return registry
                .and_then(|cursors| cursors.tool_id(TOOL_GRABBING))
                .map_or(
                    ActiveCursor::System(CursorStyle::ClosedHand),
                    ActiveCursor::Custom,
                );
        }
        CursorPolicy::NotAllowed => {
            return ActiveCursor::System(CursorStyle::OperationNotAllowed);
        }
        CursorPolicy::ResizeNs => return ActiveCursor::System(CursorStyle::ResizeUpDown),
        CursorPolicy::ResizeEw => return ActiveCursor::System(CursorStyle::ResizeLeftRight),
        CursorPolicy::ResizeNwse => {
            return ActiveCursor::System(CursorStyle::ResizeUpLeftDownRight);
        }
        CursorPolicy::ResizeNesw => {
            return ActiveCursor::System(CursorStyle::ResizeUpRightDownLeft);
        }
        _ => {}
    }

    if let Some(direction) = rotate_direction {
        return registry.map_or(ActiveCursor::Hidden, |cursors| {
            ActiveCursor::Custom(cursors.rotate_id(direction))
        });
    }

    if let Some(tool_index) = bitmap_tool_index(tool, policy) {
        if let Some(id) = registry.and_then(|cursors| cursors.tool_id(tool_index)) {
            return ActiveCursor::Custom(id);
        }
        return ActiveCursor::Hidden;
    }

    if hide_for_brush_ring && policy == CursorPolicy::SystemDefault {
        return ActiveCursor::Hidden;
    }

    match policy {
        CursorPolicy::Crosshair => ActiveCursor::System(CursorStyle::Crosshair),
        CursorPolicy::Text => ActiveCursor::System(CursorStyle::IBeam),
        CursorPolicy::Cloning => ActiveCursor::System(CursorStyle::DragCopy),
        CursorPolicy::SystemDefault | CursorPolicy::Rotate => {
            ActiveCursor::System(CursorStyle::Arrow)
        }
        CursorPolicy::OpenHand
        | CursorPolicy::Grabbing
        | CursorPolicy::NotAllowed
        | CursorPolicy::ResizeNs
        | CursorPolicy::ResizeEw
        | CursorPolicy::ResizeNwse
        | CursorPolicy::ResizeNesw => ActiveCursor::System(CursorStyle::Arrow),
    }
}

pub(crate) fn bitmap_tool_index(tool: ToolId, policy: CursorPolicy) -> Option<u8> {
    match (tool, policy) {
        (_, CursorPolicy::Cloning) => Some(TOOL_CLONE),
        (ToolId::Eyedropper, CursorPolicy::Crosshair) => Some(TOOL_EYEDROPPER),
        (ToolId::PaintBucket, CursorPolicy::Crosshair) => Some(TOOL_BUCKET),
        (ToolId::Move, CursorPolicy::SystemDefault) => Some(TOOL_MOVE),
        (ToolId::Gradient, CursorPolicy::Crosshair) => Some(TOOL_GRADIENT),
        _ => None,
    }
}

pub(crate) fn painted_cursor_size() -> f32 {
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    {
        use std::sync::OnceLock;
        static XCURSOR_SIZE: OnceLock<f32> = OnceLock::new();
        *XCURSOR_SIZE.get_or_init(|| {
            parse_painted_cursor_size(std::env::var("XCURSOR_SIZE").ok().as_deref())
        })
    }
    #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
    {
        DEFAULT_PAINTED_CURSOR_PX
    }
}

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
fn parse_painted_cursor_size(preference: Option<&str>) -> f32 {
    preference
        .and_then(|raw| raw.trim().parse::<f32>().ok())
        .filter(|px| (MIN_PAINTED_CURSOR_PX..=MAX_PAINTED_CURSOR_PX).contains(px))
        .unwrap_or(DEFAULT_PAINTED_CURSOR_PX)
}

/// 22.5-degree clockwise bucket about `center`, with 0 pointing right.
pub(crate) fn direction_bucket(center: (f64, f64), point: (f64, f64)) -> u8 {
    let angle = (point.1 - center.1).atan2(point.0 - center.0);
    let bucket = (angle / (std::f64::consts::PI / 8.0)).round();
    bucket.rem_euclid(16.0) as u8
}

#[cfg(test)]
mod painted_size_tests {
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    #[test]
    fn painted_cursor_size_follows_xcursor_size_within_sane_bounds() {
        assert_eq!(super::parse_painted_cursor_size(Some("32")), 32.0);
        assert_eq!(super::parse_painted_cursor_size(Some(" 48 ")), 48.0);
        assert_eq!(
            super::parse_painted_cursor_size(None),
            super::DEFAULT_PAINTED_CURSOR_PX
        );
        assert_eq!(
            super::parse_painted_cursor_size(Some("junk")),
            super::DEFAULT_PAINTED_CURSOR_PX
        );
        assert_eq!(
            super::parse_painted_cursor_size(Some("4")),
            super::DEFAULT_PAINTED_CURSOR_PX
        );
        assert_eq!(
            super::parse_painted_cursor_size(Some("600")),
            super::DEFAULT_PAINTED_CURSOR_PX
        );
        assert_eq!(
            super::painted_cursor_size(),
            super::parse_painted_cursor_size(std::env::var("XCURSOR_SIZE").ok().as_deref())
        );
    }

    #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
    #[test]
    fn painted_cursor_size_matches_the_native_cursor_box() {
        assert_eq!(super::painted_cursor_size(), 24.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cursor_resources_are_sixteen_64px_alpha_bitmaps() {
        assert_eq!(ROTATE_RESOURCE.len(), 271_040);
        for record in ROTATE_RESOURCE.as_chunks::<16_940>().0.iter() {
            assert_eq!(u16::from_le_bytes([record[0], record[1]]), 32);
            assert_eq!(u16::from_le_bytes([record[2], record[3]]), 32);
            let dib = &record[4..];
            assert_eq!(u32::from_le_bytes(dib[0..4].try_into().unwrap()), 40);
            assert_eq!(i32::from_le_bytes(dib[4..8].try_into().unwrap()), 64);
            assert_eq!(i32::from_le_bytes(dib[8..12].try_into().unwrap()), 128);
            assert_eq!(u16::from_le_bytes(dib[14..16].try_into().unwrap()), 32);
            let xor = &dib[40..40 + 16_384];
            let and_mask = &dib[40 + 16_384..];
            assert!(and_mask.iter().all(|&b| b == 0), "AND mask must be zero");
            assert!(
                xor.as_chunks::<4>()
                    .0
                    .iter()
                    .any(|px| (1..255).contains(&px[3])),
                "rotate cursor must carry anti-aliased partial alpha"
            );
        }
    }

    #[test]
    fn tool_cursor_resources_are_seven_64px_icons() {
        assert_eq!(TOOL_RESOURCE.len(), 118_580);
        let hotspots = [
            (6, 58),
            (5, 3),
            (5, 3),
            (5, 3),
            (22, 22),
            (32, 32),
            (32, 32),
        ];
        for (record, (hotspot_x, hotspot_y)) in
            TOOL_RESOURCE.as_chunks::<16_940>().0.iter().zip(hotspots)
        {
            assert_eq!(u16::from_le_bytes([record[0], record[1]]), hotspot_x);
            assert_eq!(u16::from_le_bytes([record[2], record[3]]), hotspot_y);
            let dib = &record[4..];
            assert_eq!(u32::from_le_bytes(dib[0..4].try_into().unwrap()), 40);
            assert_eq!(i32::from_le_bytes(dib[4..8].try_into().unwrap()), 64);
            assert_eq!(i32::from_le_bytes(dib[8..12].try_into().unwrap()), 128);
            assert_eq!(u16::from_le_bytes(dib[14..16].try_into().unwrap()), 32);
            let xor = &dib[40..40 + 16_384];
            let and_mask = &dib[40 + 16_384..];
            assert!(and_mask.iter().all(|&b| b == 0), "AND mask must be zero");
            assert!(
                xor.as_chunks::<4>()
                    .0
                    .iter()
                    .any(|px| (1..255).contains(&px[3])),
                "tool cursor must carry anti-aliased partial alpha"
            );
        }
    }

    #[test]
    fn decode_curres_record_validates_and_converts_all_23_icons() {
        for index in 0..BITMAP_TOOL_COUNT {
            let record = &TOOL_RESOURCE[index * RECORD_LEN..(index + 1) * RECORD_LEN];
            let spec = decode_curres_record(record, 32.0, TOOL_FALLBACKS[index])
                .expect("tool curres decodes");
            spec.validate().expect("tool spec validates");
            assert_eq!(spec.frames.len(), 1);
            assert_eq!(spec.frames[0].width, 64);
            assert_eq!(spec.frames[0].height, 64);
        }
        for index in 0..ROTATE_DIRECTION_COUNT {
            let record = &ROTATE_RESOURCE[index * RECORD_LEN..(index + 1) * RECORD_LEN];
            let spec = decode_curres_record(record, 32.0, CursorStyle::Crosshair)
                .expect("rotate curres decodes");
            spec.validate().expect("rotate spec validates");
            assert_eq!(spec.hotspot, point(px(16.0), px(16.0)));
        }
    }

    #[test]
    fn direction_buckets_follow_the_hovered_side() {
        let center = (100.0, 75.0);
        assert_eq!(direction_bucket(center, (110.0, 75.0)), 0, "right");
        assert_eq!(direction_bucket(center, (110.0, 65.0)), 14, "top-right");
        assert_eq!(direction_bucket(center, (100.0, 65.0)), 12, "top");
        assert_eq!(direction_bucket(center, (90.0, 75.0)), 8, "left");
        assert_eq!(direction_bucket(center, (100.0, 85.0)), 4, "bottom");
    }

    #[gpui_kit::test]
    fn registry_registers_all_23_cursors_and_resolves_affordances(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        let registry = cx
            .update(|cx| CustomCursorRegistry::register_all(cx))
            .expect("registers all 23 custom cursors");

        assert_eq!(
            resolve_active_cursor(
                Some(&registry),
                ToolId::Eyedropper,
                CursorPolicy::Crosshair,
                None,
                false
            ),
            ActiveCursor::Custom(registry.tool_id(TOOL_EYEDROPPER).unwrap())
        );
        assert_eq!(
            resolve_active_cursor(
                Some(&registry),
                ToolId::Move,
                CursorPolicy::OpenHand,
                None,
                false
            ),
            ActiveCursor::Custom(registry.tool_id(TOOL_OPEN_HAND).unwrap())
        );
        assert_eq!(
            resolve_active_cursor(
                Some(&registry),
                ToolId::Move,
                CursorPolicy::Grabbing,
                None,
                false
            ),
            ActiveCursor::Custom(registry.tool_id(TOOL_GRABBING).unwrap())
        );
        assert_eq!(
            resolve_active_cursor(
                Some(&registry),
                ToolId::Brush,
                CursorPolicy::SystemDefault,
                None,
                true
            ),
            ActiveCursor::Hidden
        );
        assert_eq!(
            resolve_active_cursor(
                Some(&registry),
                ToolId::Brush,
                CursorPolicy::NotAllowed,
                None,
                true
            ),
            ActiveCursor::System(CursorStyle::OperationNotAllowed)
        );
        assert_eq!(
            resolve_active_cursor(
                Some(&registry),
                ToolId::Crop,
                CursorPolicy::SystemDefault,
                None,
                false
            ),
            ActiveCursor::System(CursorStyle::Arrow)
        );
        assert_eq!(
            resolve_active_cursor(
                Some(&registry),
                ToolId::Crop,
                CursorPolicy::Crosshair,
                None,
                false
            ),
            ActiveCursor::System(CursorStyle::Crosshair)
        );
        assert_eq!(
            resolve_active_cursor(
                Some(&registry),
                ToolId::Move,
                CursorPolicy::Rotate,
                Some(12),
                false
            ),
            ActiveCursor::Custom(registry.rotate_id(12))
        );
    }
}
