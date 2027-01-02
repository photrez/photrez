// Command types shared by the editor, the agent and the bridge. They carry
// no serialization of their own: every JSON surface maps its own shape.

use crate::document::content::{
    BasicAdjustment, BlendMode, LayerMaskMeta, LayerType, SelectionState, ShapeParams, TextData,
    Transform2D,
};

pub type DocumentVersion = u64;
#[derive(Debug, Clone, PartialEq)]
pub struct TransformPatch {
    pub x: f64,
    pub y: f64,
    pub scale_x: f64,
    pub scale_y: f64,
    pub rotation: f64,
    // Additive flip fields (mirror of Transform2D.flipH/flipV). Optional so a
    // pre-flip caller (no flip keys) keeps the layer's flags; when present the
    // TransformLayer arm projects them onto the render layer.
    pub flip_h: Option<bool>,
    pub flip_v: Option<bool>,
}
/// One member of a group transform: the layer id and its absolute target
/// transform. The host mints these from its transform preview and sends them
/// as one `GroupTransformLayers` command.
#[derive(Debug, Clone, PartialEq)]
pub struct TransformLayerEntry {
    pub id: String,
    pub transform: TransformPatch,
}

/// The host-rendered bitmap that materializes a parametric layer's pixels at
/// rasterize time (`RasterizeLayer`). The host owns rendering (the same
/// rasterizers the compositor uses); the engine owns the metadata flip and
/// the pixel store consumes the buffer right after the command applies.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MergeBounds {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RasterizePixels {
    pub width: f64,
    pub height: f64,
    pub rgba: Vec<u8>,
}
/// The four layer-lock kinds on the wire: `base`, `transparency`, `position`
/// and `rotation`. `base` maps to `PtzLayer.locked`; the other three map to
/// their named lock fields (`lock_transparency` / `lock_position` /
/// `lock_rotation`).
#[derive(Debug, Clone, PartialEq)]
pub enum LockKind {
    Base,
    Transparency,
    Position,
    Rotation,
}

/// A whole-canvas orientation change: quarter turns and mirror flips.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CanvasTransform {
    Rotate90Cw,
    Rotate90Ccw,
    Rotate180,
    FlipHorizontal,
    FlipVertical,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    // Host owns identity + placement: active-layer is UI state the engine must
    // not assume, so the id (host-minted) and insertion index (clamped to the
    // current layer count) travel with the command. `width`/`height` seed the
    // new layer's dimensions. Typed adds carry `layer_type` + the nested payload
    // (shape_params / text_data); all three are optional, and absent means the
    // raster/normal behavior.
    AddLayer {
        id: String,
        name: String,
        width: f64,
        height: f64,
        index: usize,
        /// Optional layer origin in document space. Absent means (0, 0).
        x: Option<f64>,
        y: Option<f64>,
        layer_type: Option<LayerType>,
        shape_params: Option<ShapeParams>,
        text_data: Option<TextData>,
    },
    // Create a layer with the full initial state a cross-document copy carries:
    // full transform, opacity, blend mode, visibility, and lock. The host's
    // cross-document copy path uses it: the layer is added and those properties
    // assigned inside ONE history entry. Pixel seeding stays host-side, like
    // DuplicateLayer: the host writes the copied bitmap before sending this.
    AddLayerWithState {
        id: String,
        name: String,
        width: f64,
        height: f64,
        index: usize,
        transform: Transform2D,
        opacity: f64,
        blend_mode: BlendMode,
        visible: bool,
        locked: bool,
        layer_type: Option<LayerType>,
        shape_params: Option<ShapeParams>,
        text_data: Option<TextData>,
        basic_adjustment: Option<BasicAdjustment>,
        lock_transparency: Option<bool>,
        lock_position: Option<bool>,
        lock_rotation: Option<bool>,
        mask: Option<LayerMaskMeta>,
        clipping_mask: Option<bool>,
    },
    DeleteLayer {
        id: String,
    },
    // Delete several layers inside ONE history entry. Validation is
    // all-or-nothing: an empty list, duplicate ids, or an unknown id rejects
    // with E_INVALID and the engine is unchanged. The delta carries a Remove
    // per deleted layer in input order.
    DeleteLayers {
        ids: Vec<String>,
    },
    TransformLayer {
        id: String,
        transform: TransformPatch,
    },
    // Apply absolute transforms to several layers inside ONE history entry.
    // Validation is all-or-nothing: an empty list, duplicate ids in the list,
    // an unknown id, or a non-finite number rejects before any mutation.
    // Entries equal to the current transform are skipped; when nothing
    // changed, no history entry is created. The delta carries an Upsert per
    // changed layer, in input order.
    GroupTransformLayers {
        patches: Vec<TransformLayerEntry>,
    },
    SetOpacity {
        id: String,
        opacity: f64,
    },
    // One opacity for several selected layers inside ONE history entry.
    // Validation is all-or-nothing, exactly like `GroupTransformLayers`.
    // Unchanged targets are skipped; when nothing changed no history entry
    // is created.
    SetLayersOpacity {
        ids: Vec<String>,
        opacity: f64,
    },
    SetVisible {
        id: String,
        visible: bool,
    },
    // One visibility value for several selected layers inside ONE history
    // entry. Validation is all-or-nothing; unchanged targets are skipped.
    SetLayersVisible {
        ids: Vec<String>,
        visible: bool,
    },
    SetLocked {
        id: String,
        kind: LockKind,
        locked: bool,
    },
    // One lock state for one lock kind, across several selected layers,
    // inside ONE history entry. Validation is all-or-nothing; unchanged
    // targets are skipped.
    SetLayersLocked {
        ids: Vec<String>,
        kind: LockKind,
        locked: bool,
    },
    Rename {
        id: String,
        name: String,
    },
    Reorder {
        id: String,
        to: usize,
    },
    SetBackgroundFlag {
        id: String,
    },
    SetBlendMode {
        id: String,
        mode: BlendMode,
    },
    // One blend mode for several selected layers inside ONE history entry.
    // Validation is all-or-nothing; unchanged targets are skipped.
    SetLayersBlendMode {
        ids: Vec<String>,
        mode: BlendMode,
    },
    // Set whichever of shape/text params or the name is Some; all None is E_INVALID.
    SetLayerParams {
        id: String,
        shape_params: Option<ShapeParams>,
        text_data: Option<TextData>,
        name: Option<String>,
    },
    // Set a text layer's data and transform together in ONE history entry:
    // direct handle resizing scales the glyphs instead of the layer transform.
    SetTextGeometry {
        id: String,
        text_data: TextData,
        transform: TransformPatch,
    },
    // Set or clear the non-destructive basic adjustment for an existing layer.
    // `adjustment: Some(...)` sets it and derives has_adjustments from the values
    // (true only when a channel is non-zero); `None` clears it and sets
    // has_adjustments to false. Unknown id is a silent no-op.
    SetAdjustment {
        id: String,
        adjustment: Option<BasicAdjustment>,
    },
    // Duplicate a layer verbatim, inserting the clone directly above the source.
    // The happy path clones the source PtzLayer, derives a numeric-suffix name
    // from the engine layer set, mints a fresh resource id (the clone owns an
    // independent bitmap), and clears the background / bottom flags. Unknown id is
    // a silent no-op (engine no-ops like DeleteLayer); the host-side duplicate op
    // THROWS on unknown id - a documented divergence. The host owns identity checks
    // before sending, so the engine's no-op is safe. An empty or already present
    // new_id is rejected with E_INVALID before any mutation or history entry.
    DuplicateLayer {
        id: String,
        new_id: String,
    },
    // Duplicate several layers inside ONE history entry. Clones are inserted
    // directly above their sources, processed topmost first; ids and new_ids
    // are pairwise. Validation is all-or-nothing: the list must be non-empty,
    // of equal length, with no duplicate/empty ids, no duplicate/empty
    // new_ids, and every source must exist. Unknown-validation rejects with
    // E_INVALID and the engine is unchanged. The delta is the full restated
    // layer set in final engine order, like DuplicateLayer.
    DuplicateLayers {
        ids: Vec<String>,
        new_ids: Vec<String>,
    },
    // Merge a layer down into the one below it. The merged node inherits the bottom
    // layer's blend mode and name, is locked when either source is locked.
    // Document dims come from the seeded document size (absent -> E_INVALID).
    // Unknown id or a bottom-most layer is a silent no-op.
    MergeDown {
        id: String,
        merged_id: String,
        bounds: Option<MergeBounds>,
    },
    // Merge multiple selected layers into one raster node at the highest stack
    // position among them. Blend mode is always Normal; locked when ANY selected
    // layer is locked. Fewer than two matched ids is a silent no-op.
    MergeSelected {
        ids: Vec<String>,
        merged_id: String,
        bounds: Option<MergeBounds>,
    },
    // Flatten every layer into a single Background node (bottom flag + position/
    // rotation locks). Document dims come from the seeded document size (absent
    // -> E_INVALID). A single-layer document is a silent no-op.
    Flatten {
        merged_id: String,
    },
    // Rasterize a parametric (shape/text) layer to a plain raster layer: drop the
    // shape/text params, keep bitmap/dims/transform/adjustments. A non-parametric
    // layer is a silent no-op.
    // `pixels` carries the host-rendered bitmap that materializes the layer's
    // canonical buffer (parametric layers are metadata-only), and the layer's
    // dimensions become the bitmap's — a rasterize target always carries a bitmap
    // and bitmap-sized dims, so the rasterize step reproduces them. Optional:
    // absent reproduces the metadata-only behaviour.
    RasterizeLayer {
        id: String,
        pixels: Option<RasterizePixels>,
    },
    // Bake a layer's basic adjustment into its raster store. The host asks the
    // engine through this command when it has a non-destructive brightness/
    // contrast/saturation riding on a raster layer: one history entry drops the
    // adjustment metadata AND re-materializes the buffer with the adjustment
    // applied. `pixels` carries the host-baked buffer when the adjustment is
    // non-zero; a None-carrying command drops the metadata alone (the all-zero
    // no-op bake). A non-zero adjustment without `pixels` rejects with
    // E_INVALID and the engine is unchanged.
    ApplyBasicAdjustment {
        id: String,
        pixels: Option<RasterizePixels>,
    },
    // Crop the canvas: offset every unlocked layer by (-x, -y) and set the document
    // size to (width, height). Same contract as the engine's apply_crop_canvas
    // (unlocked layers move, document resizes; locked layers are untouched, selection
    // is cleared). Non-positive width/height is a silent no-op; non-finite inputs
    // reject with E_INVALID (stricter than the host, which would let NaN slip
    // through its comparisons).
    //
    // Divergence (the host-side guard must survive at routing time): the host
    // silently rejects dimensions above its own maximum-dimension limit, whereas
    // this arm accepts any finite size. The host guard must remain in place before
    // this command reaches the arm. JSON-wire nuance: a non-finite value inside an
    // OPTIONAL field (rotation / target dims) arrives on the wire as null -> absent,
    // so the arm treats it as no rotation / no target; the arm's non-finite E_INVALID
    // gate therefore applies to the REQUIRED numeric fields (x/y/width/height). A
    // direct caller would instead perform NaN math on the optional field.
    CropCanvas {
        x: f64,
        y: f64,
        width: f64,
        height: f64,
    },
    // Apply a non-destructive crop: recenter every unlocked layer into the crop
    // region, rotate around the crop center, scale to the (optional) target size, and
    // re-derive its transform. This is the non-destructive branch (the
    // pixel-baking delete/fill variants remain host-side). `rotation`
    // defaults to 0; `target_width`/`target_height` are an optional pair (a half-pair
    // rejects with E_INVALID). Non-positive width/height is a silent no-op; a target
    // size that resolves to <= 0 is also a silent no-op; non-finite inputs reject
    // with E_INVALID.
    //
    // Divergence (the host-side guard must survive at routing time): the host
    // silently rejects final dimensions above its own maximum-dimension limit,
    // whereas this arm accepts any finite size. JSON-wire nuance: `rotation` and
    // `target_width`/`target_height` are OPTIONAL; a non-finite value inside either
    // arrives on the wire as null -> absent, so the arm treats it as no rotation / no
    // target. The arm's non-finite E_INVALID gate therefore applies to the REQUIRED
    // fields (x/y/width/height/rotation when present); a direct caller would perform
    // NaN math on the absent-but-parsed optional field.
    ApplyCrop {
        x: f64,
        y: f64,
        width: f64,
        height: f64,
        rotation: Option<f64>,
        target_width: Option<f64>,
        target_height: Option<f64>,
        /// Destructive crop: discard every layer pixel that no longer falls
        /// inside the cropped document, in the same history step as the
        /// metadata crop. False is the non-destructive behaviour.
        delete_cropped_pixels: bool,
        /// `fillBackgroundColor`: an opaque RGBA colour baked UNDER the
        /// Background layer, so the cropped canvas never shows through.
        fill_background: Option<[u8; 4]>,
    },
    // Resize the canvas to (width, height): only the document size changes, no
    // layer is touched. Non-positive dims are a silent no-op; non-finite inputs
    // reject with E_INVALID. The document size is undoable and rides the
    // snapshot (no layer delta is emitted).
    //
    // Divergence (host-side guard must survive at routing time): a caller that
    // projects pixel memory must reject the new dimensions with
    // E_RESOURCE_LIMIT when they exceed its budget, whereas this arm has no
    // notion of a pixel-memory budget and accepts any finite size. The host
    // guard must remain in place before this command reaches the arm.
    // A non-finite width/height rejects with E_INVALID here; a JSON caller
    // that cannot carry a non-finite number rejects before this arm runs.
    ResizeCanvas {
        width: f64,
        height: f64,
    },
    /// Rotate or flip the whole canvas, every layer included, in one history step.
    TransformCanvas {
        op: CanvasTransform,
    },
    Undo,
    Redo,
    // Selection arms: selection is engine-local UI state that rides whole-document
    // snapshots (snapshot() includes it; snapshot/restore stay host-side by
    // design). These arms mutate the engine selection but commit NO history entry
    // (no begin_forward/finish_forward) and produce an empty delta — selection is
    // not an undoable transition in the command stream.
    SetSelection {
        selection: SelectionState,
    },
    ClearSelection,
    SelectAll,
    // Invert toggles the inverted flag when a selection exists; with none it mirrors
    // the host op, which falls back to select-all (full canvas from seeded canonical
    // dims; canonical absent rejects with E_INVALID like SelectAll). No history entry.
    InvertSelection,
    AddLayerMask {
        id: String,
        default_value: u8,
    },
    RemoveLayerMask {
        id: String,
    },
    SetLayerMaskFlags {
        id: String,
        enabled: Option<bool>,
        inverted: Option<bool>,
        linked: Option<bool>,
    },
    SetClippingMask {
        id: String,
        clipped: bool,
    },
    ApplyLayerMask {
        id: String,
        pixels: Option<RasterizePixels>,
    },
}
#[derive(Debug, Clone, PartialEq)]
pub struct CommandResult {
    pub document_version: DocumentVersion,
    // Present iff this step stepped a `Pixel` history entry. The cursor has
    // ALREADY moved when the host sees this, so the host must project these
    // tiles and must NOT run a pixel step of its own. `epoch`/`version` name
    // the canonical state the tiles belong to, so the host can stamp its
    // derived cache against it instead of guessing. Absent for every other
    // step.
    pub pixel_patches: Option<Vec<PixelPatchHandoff>>,
}

/// Pixel tiles one undo/redo step must replay on the host. Produced by the
/// Rust history executor when the tip is a `Pixel` entry; the host uploads them
/// and mirrors them into its derived paint surface.
#[derive(Debug, Clone, PartialEq)]
pub struct PixelPatchHandoff {
    pub layer_id: String,
    pub tiles: Vec<crate::raster::tile::TilePatch>,
    pub epoch: u64,
    pub version: u64,
}
