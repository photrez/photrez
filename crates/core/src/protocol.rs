//! Public typed protocol and wire surface. The former process-global protocol
//! registry is callerless and has been removed.
//!
//! ```compile_fail
//! use photrez_core::protocol::protocol_reset;
//! fn main() { protocol_reset("doc"); }
//! ```
// Re-export surface for the protocol engine. The implementations live in the
// `engine` bounded context (state, history, snapshot) and in `wire` (command
// envelopes, projections). The `photrez` host consumes these DTO types; no
// process-global engine registry is part of this surface.
//
// The list is item by item, never a wildcard: `wire::command::*` was an
// unreviewed public surface, and an explicit list is what makes "every exported
// type has a caller or a written contract" checkable.

pub use crate::document::identity::ResourceId;
pub use crate::document::layer::{LayerChange, LayerMeta, Rect};
pub use crate::engine::DocumentCore;
pub use crate::wire::command::{
    BrushSettings, CONTRACT_VERSION, Command, CommandEnvelope, CommandResult, DocumentVersion,
    LockKind, PixelPatchHandoff, RasterizePixels, StrokePoint, TransformLayerEntry, TransformPatch,
};
pub use crate::wire::history::{
    HistoryEntryView, HistoryQuery, Origin, PayloadKind, PendingExternalView,
};
pub use crate::wire::projection::{ProtocolError, RenderDelta, RenderSnapshot};

use crate::document::content::BlendMode;

/// Accept `#RGB`, `#RRGGBB`, and the four-byte `#RRGGBBAA` form used by
/// destructive crop's background fill. The `#` is optional.
pub fn parse_rgba_hex(value: &str) -> Option<[u8; 4]> {
    let digits = value.strip_prefix('#').unwrap_or(value);
    let expanded: String = match digits.len() {
        3 => digits.chars().flat_map(|c| [c, c]).collect(),
        6 | 8 => digits.to_string(),
        _ => return None,
    };
    if !expanded.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let byte = |index: usize| u8::from_str_radix(&expanded[index..index + 2], 16).ok();
    Some([
        byte(0)?,
        byte(2)?,
        byte(4)?,
        if expanded.len() == 8 { byte(6)? } else { 255 },
    ])
}

/// Parse the blend-mode name used by the agent and the editor bridge.
pub fn parse_blend(value: &str) -> Option<BlendMode> {
    match value {
        "normal" => Some(BlendMode::Normal),
        "multiply" => Some(BlendMode::Multiply),
        "screen" => Some(BlendMode::Screen),
        "overlay" => Some(BlendMode::Overlay),
        "darken" => Some(BlendMode::Darken),
        "lighten" => Some(BlendMode::Lighten),
        "color-dodge" => Some(BlendMode::ColorDodge),
        "color-burn" => Some(BlendMode::ColorBurn),
        "soft-light" => Some(BlendMode::SoftLight),
        "hard-light" => Some(BlendMode::HardLight),
        "difference" => Some(BlendMode::Difference),
        "exclusion" => Some(BlendMode::Exclusion),
        _ => None,
    }
}

/// The inverse of [`parse_blend`], so change records can be fed back into setters.
pub fn blend_name(mode: &BlendMode) -> &'static str {
    match mode {
        BlendMode::Normal => "normal",
        BlendMode::Multiply => "multiply",
        BlendMode::Screen => "screen",
        BlendMode::Overlay => "overlay",
        BlendMode::Darken => "darken",
        BlendMode::Lighten => "lighten",
        BlendMode::ColorDodge => "color-dodge",
        BlendMode::ColorBurn => "color-burn",
        BlendMode::SoftLight => "soft-light",
        BlendMode::HardLight => "hard-light",
        BlendMode::Difference => "difference",
        BlendMode::Exclusion => "exclusion",
    }
}

/// Parse the layer lock name used by the agent and the editor bridge.
pub fn parse_lock(value: &str) -> Option<LockKind> {
    match value {
        "base" => Some(LockKind::Base),
        "transparency" => Some(LockKind::Transparency),
        "position" => Some(LockKind::Position),
        "rotation" => Some(LockKind::Rotation),
        _ => None,
    }
}
