//! Typed application state for the native shell.

use crate::units::DimensionUnit;
use photrez_core::document::layer_params::{ShapeFillKind, ShapeKind, TextAlign};

mod defaults;
mod new_document;
mod sessions;

pub use new_document::*;
pub use sessions::*;

// ── enums ─────────────────────────────────────────────────────────────────────

/// The ten tools the tool rail exposes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolId {
    Move,
    Selection,
    Crop,
    Eyedropper,
    Brush,
    Eraser,
    PaintBucket,
    Gradient,
    Shape,
    Text,
}

/// Which tab of the InspectorDock is showing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum InspectorTab {
    #[default]
    Properties,
    Adjustments,
}

/// Which tab of the LayerDock is showing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum LayerTab {
    #[default]
    Layers,
    History,
}

/// The right dock's arrangement: two columns side by side, or one column
/// with the inspector above the Layers/History dock.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum RightDockLayout {
    #[default]
    SideBySide,
    Stacked,
}

/// The open-document loading overlay: an indeterminate wait or real progress.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LoadingState {
    Indeterminate,
    Progress(f32),
}

/// The selection tool's sub-variant.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum SelectionShape {
    #[default]
    Rect,
    Ellipse,
}

/// A top-level application menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuId {
    File,
    Edit,
    Image,
    Layer,
    View,
    Window,
    Help,
    Settings,
}

impl MenuId {
    pub fn index(self) -> usize {
        self as usize
    }
}

/// A shell dialog reachable through the menu command surface.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DialogId {
    NewDocument,
    Settings,
    About,
    DirtyClose,
    Recovery,
    Export,
    SaveFlattenConfirm,
    SaveQuality,
    PaintAdjustmentPrompt,
    RasterizeLayerPrompt,
    Print,
    ResizeCanvas,
    #[cfg(feature = "agent-bridge")]
    AgentConsent,
}

#[derive(Clone, Debug)]
pub struct CancelSlot(pub std::sync::Arc<std::sync::atomic::AtomicBool>);

impl CancelSlot {
    pub fn new() -> Self {
        Self(std::sync::Arc::new(std::sync::atomic::AtomicBool::new(
            false,
        )))
    }

    pub fn cancel(&self) {
        self.0.store(true, std::sync::atomic::Ordering::Relaxed);
    }

    pub fn flag(&self) -> std::sync::Arc<std::sync::atomic::AtomicBool> {
        std::sync::Arc::clone(&self.0)
    }
}

impl Default for CancelSlot {
    fn default() -> Self {
        Self::new()
    }
}

impl PartialEq for CancelSlot {
    fn eq(&self, other: &Self) -> bool {
        std::sync::Arc::ptr_eq(&self.0, &other.0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum SaveProgressPhase {
    #[default]
    Idle,
    Encoding,
    Writing,
    Done,
    Cancelled,
    Error,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct SaveProgressState {
    pub phase: SaveProgressPhase,
    pub label: String,
    pub cancellable: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SaveFlattenConfirmState {
    pub doc_id: String,
    pub path: std::path::PathBuf,
    pub format: ExportFormat,
    pub layer_count: usize,
    pub save_ptz_backup: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SaveQualityState {
    pub doc_id: String,
    pub path: std::path::PathBuf,
    pub format: ExportFormat,
    pub quality: u8,
    pub adopt_as_save_as: bool,
}

/// Export formats the dialog offers (`ImageFormat::from_export_path`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ExportFormat {
    #[default]
    Png,
    Jpeg,
    WebP,
}

impl ExportFormat {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg => "jpg",
            Self::WebP => "webp",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Png => "PNG",
            Self::Jpeg => "JPEG",
            Self::WebP => "WebP",
        }
    }
}

// ── layers ────────────────────────────────────────────────────────────────────

/// One row in the Layers panel. `core_id` is the projected document layer id;
/// `None` means the row is demo/seed data with no document behind it.
#[derive(Clone, Debug, PartialEq)]
pub struct LayerRow {
    pub id: u64,
    pub name: String,
    pub core_id: Option<String>,
}

/// Per-layer visibility/lock flags, index-aligned with [`AppState::layers`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LayerFlags {
    pub visible: bool,
    pub locked: bool,
    /// The layer carries a basic adjustment (brightness/contrast/saturation).
    /// Core stores it as `PtzLayer::has_adjustments`; the row shows its
    /// indicator.
    pub has_adjustments: bool,
    /// `PtzLayer::lock_transparency` / `lock_position` / `lock_rotation`;
    /// the Lock header's three partial-lock toggles read and write them.
    pub lock_transparency: bool,
    pub lock_position: bool,
    pub lock_rotation: bool,
    /// Background layers cannot be locked; the header disables its toggles and
    /// their tooltips say to rename instead.
    pub is_background: bool,
    /// The core layer is a text layer; its row thumbnail carries the small
    /// accent "T" badge.
    pub is_text: bool,
}

/// The live selection preview: rect, rotation and shape.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SelectionDragPreview {
    pub rect: [f64; 4],
    pub angle: f64,
    pub ellipse: bool,
}

/// What the transform rows show for the selected layer: position, rotation, its
/// size in document pixels and the scale that produced that size. The size is
/// the scaled frame, so a layer at half scale reads half its source width.
///
/// The three lock flags decide which rows answer an edit: `locked` stops all of
/// them, `lock_position` stops X and Y, `lock_rotation` stops R. The guard is
/// per row, not per panel.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LayerTransformReadout {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub rotation: f64,
    pub scale_x: f64,
    pub scale_y: f64,
    pub locked: bool,
    pub lock_position: bool,
    pub lock_rotation: bool,
    /// A Background refuses size edits even when an axis lock is cleared.
    pub background: bool,
    /// Either flip flag is set; Reset clears them.
    pub flipped: bool,
}

impl LayerTransformReadout {
    /// Whether one transform row answers an edit. `axis` is the field id's
    /// last letter: `x`, `y`, `w`, `h` or `r`.
    pub fn editable(&self, axis: char) -> bool {
        if self.locked {
            return false;
        }
        match axis {
            'x' | 'y' => !self.lock_position,
            'r' => !self.lock_rotation,
            'w' | 'h' => !(self.background && self.lock_position),
            _ => true,
        }
    }
}

/// One open-document tab in the strip.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TabRow {
    pub doc_id: String,
    pub name: String,
    pub dirty: bool,
}

/// One archive in the startup recovery prompt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecoveryEntry {
    pub doc_id: String,
    pub name: String,
    /// An open session already holds this document. The prompt names it, because
    /// restoring then acts on the document on screen instead of adding a tab.
    pub already_open: bool,
}

/// The Resize Canvas dialog's editable dimensions.
#[derive(Clone, Debug, PartialEq)]
pub struct ResizeSession {
    /// Canonical sizes in pixels; the text buffers below are display only.
    pub width_px: u32,
    pub height_px: u32,
    pub width: crate::text_edit::TextEditBuffer,
    pub height: crate::text_edit::TextEditBuffer,
    /// Active field: `Some(0)` = width, `Some(1)` = height, `None` = blurred.
    pub field: Option<u8>,
    pub unit: DimensionUnit,
    /// The document aspect ratio captured when the dialog opened.
    pub aspect: f64,
    pub aspect_locked: bool,
    /// The field the user last typed into; the aspect lock derives the other.
    pub edited: Option<u8>,
}

/// One in-flight layer rename.
#[derive(Clone, Debug, PartialEq)]
pub struct RenameSession {
    pub layer_id: String,
    pub edit: crate::text_edit::TextEditBuffer,
}

/// The New Document dialog's category tabs, in display order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum NewDocCategory {
    #[default]
    Paper,
    SocialMedia,
    WebVideo,
    Photography,
}

/// One preset card in the New Document dialog.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NewDocPreset {
    pub name: &'static str,
    pub width: u32,
    pub height: u32,
}

// ── state clusters ───────────────────────────────────────────────────────────

/// A laid-out element rectangle, shared so pointer math reads one cell.
pub type BoundsCell = std::rc::Rc<std::cell::Cell<Option<gpui_kit::Bounds<gpui_kit::Pixels>>>>;
/// Laid-out document tab rectangles in strip order, refreshed each frame.
pub type TabBoundsCell =
    std::rc::Rc<std::cell::RefCell<Vec<(String, gpui_kit::Bounds<gpui_kit::Pixels>)>>>;
/// A pointer capture held across renders while a drag is in flight.
pub type CaptureCell = std::rc::Rc<std::cell::Cell<Option<gpui_kit::HitboxId>>>;
/// A bar-slider pointer capture: the owning slider and its captured hitbox.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SliderCapture {
    pub target: SliderTarget,
    pub hitbox_id: gpui_kit::HitboxId,
}
pub type SliderCaptureCell = std::rc::Rc<std::cell::Cell<Option<SliderCapture>>>;

/// The five settings the brush and the eraser each own.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BrushSettings {
    /// Diameter in document pixels.
    pub size: f64,
    /// Edge hardness in `0..=1`.
    pub hardness: f64,
    /// Stroke alpha multiplier (`opacity * flow`).
    pub opacity: f64,
    pub flow: f64,
    /// Smoothing strength in `0..=70` (`PaintSmoother` window).
    pub smoothing: f64,
}

impl Default for BrushSettings {
    fn default() -> Self {
        Self {
            size: 20.0,
            hardness: 0.8,
            opacity: 1.0,
            flow: 1.0,
            smoothing: 0.0,
        }
    }
}

/// The crop tool's pending frame, bar options and inline field buffers.
#[derive(Clone, Debug, PartialEq)]
pub struct CropState {
    /// The pending rectangle in document space (x, y, w, h).
    pub rect: Option<[f64; 4]>,
    /// A Classic frame hidden on the pasteboard for later restoration.
    pub hidden_preview: Option<crate::crop_geometry::CropSnapshot>,
    /// Mini undo/redo for the crop frame.
    pub history: Vec<crate::crop_geometry::CropSnapshot>,
    pub redo: Vec<crate::crop_geometry::CropSnapshot>,
    /// Modern moves the image under a fixed frame; Classic moves the frame.
    pub interaction: crate::crop_geometry::CropInteraction,
    /// The Modern image offset in logical screen pixels.
    pub offset: (f64, f64),
    /// Rotation in degrees for the crop preview.
    pub rotation: f64,
    /// The active crop composition guide.
    pub guides: crate::crop_geometry::CropGuides,
    /// The bar mode: the frame follows the drag, a ratio, or a size target.
    pub mode: crate::crop_aspect::CropMode,
    /// The active ratio when `mode` is `Ratio`.
    pub aspect: Option<(u32, u32)>,
    /// The three most recent ratios, newest first.
    pub recent_ratios: Vec<(u32, u32)>,
    /// The pixel target the Size mode writes.
    pub size_target: Option<(u32, u32)>,
    pub size_unit: crate::crop_aspect::CropSizeUnit,
    /// Display buffers for the Size fields, kept in the chosen unit so a
    /// round-trip does not drift.
    pub size_w: String,
    pub size_h: String,
    pub size_field: usize,
    /// The field buffer while a Size/Custom value is being typed.
    pub edit: Option<crate::text_edit::TextEditBuffer>,
    pub edit_dirty: bool,
    pub edit_field: crate::crop_geometry::CropField,
    pub ratio_open: bool,
    pub unit_open: bool,
    /// `Delete`: discard pixels outside the crop (on by default).
    pub delete_pixels: bool,
    /// `Fill BG`: bake the background colour under the crop.
    pub fill_background: bool,
    /// Test seam: the flags actually sent to core on the last Apply.
    #[cfg(test)]
    pub last_flags: Option<(bool, Option<[u8; 4]>)>,
}

impl Default for CropState {
    fn default() -> Self {
        Self {
            rect: None,
            hidden_preview: None,
            history: Vec::new(),
            redo: Vec::new(),
            interaction: crate::crop_geometry::CropInteraction::Modern,
            offset: (0.0, 0.0),
            rotation: 0.0,
            guides: crate::crop_geometry::CropGuides::Thirds,
            mode: crate::crop_aspect::CropMode::Free,
            aspect: None,
            recent_ratios: Vec::new(),
            size_target: None,
            size_unit: crate::crop_aspect::CropSizeUnit::Px,
            size_w: "800".to_string(),
            size_h: "600".to_string(),
            size_field: 0,
            edit: None,
            edit_dirty: false,
            edit_field: crate::crop_geometry::CropField::Size,
            ratio_open: false,
            unit_open: false,
            delete_pixels: true,
            fill_background: true,
            #[cfg(test)]
            last_flags: None,
        }
    }
}

/// Async status of a print job while the Print dialog stays open.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum PrintJobStatus {
    #[default]
    Idle,
    Preparing,
    Sent,
    Error(String),
}

/// The Print dialog's options, driver data and layout controls.
#[derive(Clone, Debug, PartialEq)]
pub struct PrintState {
    pub copies: u32,
    pub landscape: bool,
    pub paper: usize,
    pub printers: Vec<String>,
    /// Why the printer list could not be read. The dialog reports the failure
    /// instead of showing an empty list, because an unreadable spool and no
    /// installed printers look identical otherwise.
    pub error: Option<String>,
    pub printer: usize,
    /// Print layout options driven by the PrintInspector.
    pub margins_mm: f64,
    pub center_on_page: bool,
    pub left_offset_mm: f64,
    pub top_offset_mm: f64,
    pub scale_to_fit: bool,
    pub scale_percent: u32,
    pub pre_fit_scale: u32,
    pub unit: String,
    pub show_paper_white: bool,
    pub printer_setup_open: bool,
    pub color_open: bool,
    pub position_open: bool,
    pub paper_open: bool,
    pub unit_open: bool,
    pub printer_open: bool,
    pub preview_loading: bool,
    pub preview_generation: u64,
    pub job_status: PrintJobStatus,
    pub job_generation: u64,
    /// Driver-reported paper sizes; `None` means no enumeration has run.
    pub papers: Option<Vec<crate::services::print::PaperSize>>,
    /// Why the driver refused to list its paper sizes. The dialog prints the
    /// reason instead of showing an empty list, as the printer row does.
    pub papers_error: Option<String>,
    /// The dialog's printed Width and Height at 100 % scale, measured in the
    /// unit the dialog shows. A typed size edit divides by this basis to get
    /// the scale percentage, so the edit needs no inverse unit conversion.
    pub size_basis: Option<(f64, f64)>,
}

impl Default for PrintState {
    fn default() -> Self {
        Self {
            copies: 1,
            landscape: false,
            paper: 0,
            printers: Vec::new(),
            error: None,
            printer: 0,
            margins_mm: 5.0,
            center_on_page: true,
            left_offset_mm: 5.0,
            top_offset_mm: 5.0,
            scale_to_fit: true,
            scale_percent: 100,
            pre_fit_scale: 100,
            unit: "mm".to_string(),
            show_paper_white: true,
            printer_setup_open: true,
            color_open: false,
            position_open: true,
            paper_open: false,
            unit_open: false,
            printer_open: false,
            preview_loading: false,
            preview_generation: 0,
            job_status: PrintJobStatus::Idle,
            job_generation: 0,
            papers: None,
            papers_error: None,
            size_basis: None,
        }
    }
}

/// Tabbable focus handles, installed at App construction.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FocusHandles {
    /// One handle per inline numeric field, in `NUM_FIELD_IDS` order.
    pub num_fields: Vec<gpui_kit::FocusHandle>,
    /// One handle per slider track, indexed by `SliderTarget::index`.
    pub sliders: Vec<gpui_kit::FocusHandle>,
    /// The Move bar toggles.
    pub move_snap: Option<gpui_kit::FocusHandle>,
    pub move_auto_select: Option<gpui_kit::FocusHandle>,
    pub move_transform: Option<gpui_kit::FocusHandle>,
    /// One handle per New Document text field, indexed by
    /// `AppState::new_document_field_index`.
    pub new_document_fields: Vec<gpui_kit::FocusHandle>,
    /// One handle per Resize Canvas size field (0 width, 1 height).
    pub resize_fields: Vec<gpui_kit::FocusHandle>,
    /// The inline layer-rename field.
    pub rename_field: Option<gpui_kit::FocusHandle>,
    /// Crop bar keyboard targets: guide, size unit and the Classic toggle.
    pub crop_guide: Option<gpui_kit::FocusHandle>,
    pub crop_unit: Option<gpui_kit::FocusHandle>,
    pub crop_classic: Option<gpui_kit::FocusHandle>,
    /// The option bar's overflow trigger.
    pub more_trigger: Option<gpui_kit::FocusHandle>,
    /// Holds the open dialog's subtree in the keyboard cycle, so Tab cannot
    /// reach the shell behind a modal.
    pub dialog_trap: Option<gpui_kit::FocusHandle>,
}

/// Laid-out rectangles and pointer captures, refreshed as the UI lays out.
#[derive(Clone, Debug, PartialEq)]
pub struct MeasuredBounds {
    pub export_quality_slider: BoundsCell,
    pub print_scale_slider: BoundsCell,
    /// The Adjustments panel's Bright/Contrast/Saturate tracks, in that order.
    pub adjustment_sliders: [BoundsCell; 3],
    /// The Navigator's zoom track, for pointer-to-zoom math.
    pub nav_zoom_track: BoundsCell,
    /// The Navigator zoom track's pointer capture, held across renders so a
    /// drag started on the track keeps routing move and release events.
    pub nav_zoom_capture: CaptureCell,
    /// Pointer capture for the Navigator preview's drag-to-pan surface.
    pub nav_pan_capture: CaptureCell,
    /// The crop ratio and size-unit triggers, so their lists paint in the
    /// overlay layer instead of inside the fixed-height bar.
    pub crop_ratio: BoundsCell,
    pub crop_unit: BoundsCell,
    /// The Crop bar's straighten track.
    pub crop_straighten_slider: BoundsCell,
    /// The Paint Bucket tolerance slider.
    pub tolerance_slider: BoundsCell,
    /// The Brush/Eraser bar's wide Size slider.
    pub brush_bar_size: BoundsCell,
    /// The Properties panel's opacity track.
    pub opacity_slider: BoundsCell,
    /// The Layers header's opacity popover panel (click-away).
    pub layers_opacity_panel: BoundsCell,
    /// The Layers header's opacity popover track.
    pub layers_opacity_slider: BoundsCell,
    /// Pointer capture held by the bar slider while dragging.
    pub slider_capture: SliderCaptureCell,
    /// Pointer capture held by the Print preview reposition surface while dragging.
    pub print_preview_capture: CaptureCell,
    /// The open option-bar dropdown panel (click-away).
    pub select_panel: BoundsCell,
    /// The open Print dialog dropdown (printer, paper or unit).
    pub print_select_panel: BoundsCell,
    /// The overflow panel itself (click-away), held apart from the dropdown
    /// cell because a preset list opens inside the overflow.
    pub more_panel: BoundsCell,
    /// The overflow trigger, so its panel can flip before it leaves the column.
    pub more_trigger: BoundsCell,
    /// The shape bar's stroke popover (click-away).
    pub stroke_panel: BoundsCell,
    /// The shape bar's fill popover (click-away).
    pub fill_panel: BoundsCell,
    /// The text bar's stroke popover and width slider.
    pub text_stroke_panel: BoundsCell,
    pub text_stroke_slider: BoundsCell,
    /// The brush/eraser right-click menu's sliders.
    pub brush_menu_size: BoundsCell,
    pub brush_menu_hardness: BoundsCell,
    pub brush_menu_strength: BoundsCell,
    /// The brush/eraser right-click menu panel (click-away).
    pub brush_menu_panel: BoundsCell,
    /// The inline layer-rename field (outside-click commit).
    pub rename_field: BoundsCell,
    /// Pointer capture held by a brush-menu slider while dragging.
    pub brush_menu_capture: SliderCaptureCell,
    /// Each top-level menu trigger's laid-out box, indexed by `MenuId`.
    pub menu_trigger: [BoundsCell; 8],
    /// Scrollable document-tab viewport bounds for pointer-captured hit testing.
    pub tab_strip: BoundsCell,
    /// Per-tab laid-out bounds in strip order, refreshed each frame.
    pub document_tabs: TabBoundsCell,
}

impl Default for MeasuredBounds {
    fn default() -> Self {
        Self {
            export_quality_slider: BoundsCell::default(),
            print_scale_slider: BoundsCell::default(),
            adjustment_sliders: std::array::from_fn(|_| BoundsCell::default()),
            nav_zoom_track: BoundsCell::default(),
            nav_zoom_capture: CaptureCell::default(),
            nav_pan_capture: CaptureCell::default(),
            crop_ratio: BoundsCell::default(),
            crop_unit: BoundsCell::default(),
            crop_straighten_slider: BoundsCell::default(),
            tolerance_slider: BoundsCell::default(),
            brush_bar_size: BoundsCell::default(),
            opacity_slider: BoundsCell::default(),
            layers_opacity_slider: BoundsCell::default(),
            layers_opacity_panel: BoundsCell::default(),
            slider_capture: SliderCaptureCell::default(),
            print_preview_capture: CaptureCell::default(),
            select_panel: BoundsCell::default(),
            print_select_panel: BoundsCell::default(),
            more_panel: BoundsCell::default(),
            more_trigger: BoundsCell::default(),
            stroke_panel: BoundsCell::default(),
            fill_panel: BoundsCell::default(),
            text_stroke_panel: BoundsCell::default(),
            text_stroke_slider: BoundsCell::default(),
            brush_menu_size: BoundsCell::default(),
            brush_menu_hardness: BoundsCell::default(),
            brush_menu_strength: BoundsCell::default(),
            brush_menu_panel: BoundsCell::default(),
            rename_field: BoundsCell::default(),
            brush_menu_capture: SliderCaptureCell::default(),
            menu_trigger: std::array::from_fn(|_| BoundsCell::default()),
            tab_strip: BoundsCell::default(),
            document_tabs: TabBoundsCell::default(),
        }
    }
}

// ── AppState ──────────────────────────────────────────────────────────────────

/// Snapshot the Performance settings section reads: current usage against the
/// active cap, and the current renderer and history choices.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PerformanceSnapshot {
    pub memory_used_bytes: u64,
    pub memory_limit_bytes: u64,
    pub gpu_auto: bool,
    /// `None` is `Auto`.
    pub memory_limit_mb: Option<u32>,
    pub history_states: usize,
    /// Seconds between autosaves; `0` is Off.
    pub autosave_interval_secs: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AppState {
    pub active_tool: ToolId,
    pub inspector_tab: InspectorTab,
    pub layer_tab: LayerTab,
    pub dock_open: bool,
    pub right_dock_layout: RightDockLayout,
    pub has_document: bool,
    /// Layer rows shown in the Layers panel, top of the stack first.
    pub layers: Vec<LayerRow>,
    /// Visibility/lock flags, index-aligned with `layers`.
    pub layer_flags: Vec<LayerFlags>,
    /// `id` of the primary selected row.
    pub selected_layer: u64,
    /// All selected row ids (Ctrl-click adds/removes; the primary is last).
    pub selected_layers: Vec<u64>,
    /// Core id the layer-editing tools keep targeting after the transform
    /// selection is cleared. Paint owns this target; the Move box does not.
    pub paint_target_core_id: Option<String>,
    /// History rows projected from the active document's core stream.
    pub history: Vec<HistoryRow>,
    /// `chrome-hidden`: the rail, option bar, dock and status bar hidden while
    /// the title bar and the document tabs stay.
    pub chrome_visible: bool,
    /// The last save failure, shown in the status bar until a save succeeds.
    /// `None` is the resting state.
    pub status_error: Option<String>,
    /// The live toast stack, oldest first, capped at three.
    pub toasts: Vec<Toast>,
    pub next_toast_id: u64,
    /// The active document's display name and id, projected for the tab strip.
    pub document_name: String,
    pub document_id: Option<String>,
    /// Projected open-document tabs and the active one.
    pub tabs: Vec<TabRow>,
    pub active_tab: Option<String>,
    pub selection_shape: SelectionShape,
    /// The right-click sub-variant popover is open.
    pub selection_flyout_open: bool,
    pub open_menu: Option<MenuId>,
    /// The canvas context menu's window position, if open.
    pub context_menu: Option<(f32, f32)>,
    /// The Layers row context menu: window position and the core id of the
    /// clicked row. The menu resolves its items from live state at render.
    pub layer_context_menu: Option<(f32, f32, String)>,
    pub active_dialog: Option<DialogId>,
    /// The open-document loading overlay; `None` at rest.
    pub loading: Option<LoadingState>,
    /// A background pixel job's short label; `None` at rest. Non-blocking.
    pub heavy_op: Option<&'static str>,
    /// The New Document dialog's form; `None` until the dialog opens.
    pub new_document: Option<NewDocumentSession>,
    /// Auto-save status shown in the footer (`Saving...` / `Saved` / error).
    pub autosave_status: AutosaveStatus,
    pub autosave_error: Option<String>,
    /// Recoverable autosave documents offered at startup.
    pub recovery_entries: Vec<RecoveryEntry>,
    /// Recent project paths, newest first (File menu).
    pub recent_files: Vec<String>,
    /// Export dialog state.
    pub export_format: ExportFormat,
    pub export_quality: u8,
    /// The Export dialog's format list is open.
    pub export_format_open: bool,
    pub export_in_progress: bool,
    pub export_done_name: Option<String>,
    pub export_error: Option<String>,
    pub save_progress: SaveProgressState,
    pub save_generation: u64,
    pub save_cancel: Option<CancelSlot>,
    pub autosave_cancel: Option<CancelSlot>,
    pub save_flatten: Option<SaveFlattenConfirmState>,
    pub save_quality: Option<SaveQualityState>,
    pub paint_adjustment_prompt: Option<(String, String, (i32, i32, i32))>,
    pub rasterize_prompt_is_text: bool,
    pub print: PrintState,
    /// Foreground paint colour (RGBA), defaulting to the brand amber.
    pub fg_color: [u8; 4],
    /// Background colour (RGBA); the gradient's second stop and the fill
    /// source for background-filled areas.
    pub bg_color: [u8; 4],
    /// The open colour picker, if any.
    pub color_picker: Option<ColorPickerSession>,
    /// The brush and the eraser each keep their own five settings.
    pub brush: BrushSettings,
    pub eraser: BrushSettings,
    /// Index into the brush preset cycle for the active paint tool.
    pub brush_preset_index: usize,
    /// The eraser's own preset index, so brush presets never leak across tools.
    pub eraser_preset_index: usize,
    pub fill_tolerance: u32,
    pub fill_contiguous: bool,
    pub gradient_radial: bool,
    pub gradient_reverse: bool,
    pub gradient_fg_transparent: bool,
    /// Text tool defaults used when a text layer is created.
    pub text_font_family: String,
    pub text_font_size: f64,
    /// True once the user edits the size field, so the smart default stops.
    pub text_font_size_custom: bool,
    pub text_font_weight: f64,
    pub text_italic: bool,
    pub text_align: TextAlign,
    pub shape_kind: ShapeKind,
    pub shape_fill_mode: ShapeFillKind,
    pub shape_fill: bool,
    pub shape_stroke: bool,
    pub shape_stroke_width: f64,
    pub shape_stroke_color: [u8; 4],
    pub shape_radius: f64,
    pub shape_arrow_head: bool,
    /// Text tool stroke defaults, used in draw
    /// mode and synced by edit-mode changes.
    pub text_stroke_width: f64,
    pub text_stroke_color: [u8; 4],
    pub text_stroke_align: photrez_core::document::layer_params::TextStrokeAlign,
    /// The selected layer's opacity and blend label, projected with the rows.
    pub layer_opacity: f64,
    pub layer_blend: String,
    /// Eyedropper auto-copies the sampled HEX to the OS clipboard.
    pub auto_copy_hex: bool,
    /// Union AABB `(x, y, w, h)` of a multi-layer selection, projected with the
    /// rows; `None` for zero or one selected layer.
    pub multi_bounds: Option<(f64, f64, f64, f64)>,
    /// The selected layer's type and text parameters (projected).
    pub selected_layer_type: Option<String>,
    pub selected_text_font_size: f64,
    /// The selected text layer's family, `None` when it carries no text data.
    pub selected_text_font_family: Option<String>,
    pub selected_text_line_height: f64,
    pub selected_text_letter_spacing: f64,
    pub selected_text_font_weight: f64,
    pub selected_text_italic: bool,
    pub selected_text_align: TextAlign,
    /// The selected text layer's box mode, projected for the option bar.
    pub selected_text_box_mode: photrez_core::document::layer_params::TextBoxMode,
    pub selected_text_underline: bool,
    pub selected_text_strikethrough: bool,
    pub selected_text_uppercase: bool,
    /// The selected text layer's colour as RGBA, `None` when the projected
    /// layer carries no text data.
    pub selected_text_color: Option<[u8; 4]>,
    /// The selected text layer's stroke, projected like the other text
    /// parameters; `None` colour when the projected layer has no text data.
    pub selected_text_stroke_width: f64,
    pub selected_text_stroke_color: Option<[u8; 4]>,
    pub selected_text_stroke_align: photrez_core::document::layer_params::TextStrokeAlign,
    /// The selected shape layer's parameters, `None` when the projected layer
    /// is not a shape. Drives the shape bar's edit mode.
    pub selected_shape: Option<photrez_core::document::layer_params::ShapeParams>,
    pub text_underline: bool,
    pub text_strikethrough: bool,
    pub text_uppercase: bool,
    /// The selected layer's basic adjustment values (projected).
    pub adjustment_brightness: f64,
    pub adjustment_contrast: f64,
    pub adjustment_saturation: f64,
    /// The selected layer's name and pixel size, for the Adjustments panel's
    /// Selected Layer card.
    pub active_layer_name: String,
    pub active_layer_width: u32,
    pub active_layer_height: u32,
    /// Whether the selected layer owns a pixel store; drives the panel's
    /// no-pixels hint.
    pub active_layer_has_pixels: bool,
    /// The on-canvas pointer HUD, `None` when no gesture needs one.
    pub hud: Option<HudInfo>,
    /// The gradient drag readout (distance/angle) while the guide line paints.
    pub gradient_badge: Option<GradientBadge>,
    /// Smart-guide snapping for Move/resize.
    pub snap_enabled: bool,
    /// Let Move/resize snap to other layers' edges and centres.
    pub snap_to_layers: bool,
    /// Let Move/resize snap to the canvas edges and centre.
    pub snap_to_canvas: bool,
    /// Move-tool click selects the layer under the pointer.
    pub move_auto_select: bool,
    /// Draw the interactive transform frame/handles.
    pub show_transform_controls: bool,
    /// Keep the two size axes at one ratio. Shared by the Move bar's ratio
    /// toggle and the Properties panel's link button, which drive the same
    /// state. It starts on.
    pub constrain_ratio: bool,
    /// Which not-yet-built adjustment groups are expanded, by section id. Each
    /// group opens independently and shows its In Development card.
    pub open_adjustment_sections: Vec<String>,
    /// Whether the Navigator section's body is collapsed to its header.
    pub navigator_collapsed: bool,
    pub crop: CropState,
    /// The live selection marquee while a drag is in flight; the committed
    /// selection lives in core and is projected through the overlay builder.
    pub selection_drag: Option<SelectionDragPreview>,
    /// The open text editor, if any.
    pub text_edit: Option<TextEditSession>,
    /// The open layer-rename prompt, if any.
    pub rename_layer: Option<RenameSession>,
    /// The open inline numeric edit, if any.
    pub num_field: Option<NumFieldSession>,
    pub focus: FocusHandles,
    pub bounds: MeasuredBounds,
    /// The option-bar dropdown currently open, if any.
    pub open_select: Option<&'static str>,
    /// The font picker's live search query.
    pub font_search: crate::text_edit::TextEditBuffer,
    /// The font picker's keyboard-highlighted row.
    pub font_cursor: usize,
    /// Whether the font picker lists only pinned favorites.
    pub font_favorites_only: bool,
    /// The family previewed on the canvas without committing.
    pub font_preview: Option<String>,
    /// Recently used font families, newest first.
    pub recent_fonts: Vec<String>,
    /// Pinned favorite font families.
    pub favorite_fonts: Vec<String>,
    /// The option bar's overflow (`MoreDropdown`) panel, independent of
    /// `open_select` so a preset list can open inside it.
    pub more_open: bool,
    /// A layer drag is in flight (a cross-document move). Set on drag start,
    /// cleared on drop anywhere the payload can land and on Escape; used by
    /// the tab hover-to-switch timer, which only makes sense mid-drag.
    pub layer_drag_active: bool,
    /// The core id of the row a cross-document layer drag started from, so
    /// its own row can take the dimmed "being dragged" look.
    pub layer_drag_source: Option<String>,
    /// The tab currently under the pointer during a cross-document layer
    /// drag, used to highlight the drop target and dim the other tabs.
    pub layer_drag_hover_tab: Option<String>,
    pub select_cursor: usize,
    pub select_count: usize,
    /// The shape bar's stroke popover is open.
    pub stroke_popover_open: bool,
    /// The shape bar's fill popover is open.
    pub fill_popover_open: bool,
    /// The text bar's stroke popover is open.
    pub text_stroke_popover_open: bool,
    /// The Layers header's opacity popover is open.
    pub layers_opacity_open: bool,
    /// The brush/eraser right-click menu's anchor in window pixels, if open.
    pub brush_menu: Option<(f32, f32)>,
    /// Control whose tooltip is showing, if any. A `String` because layer-row
    /// tooltips carry the row's numeric id, which no static key can encode.
    /// The id arrives on hover enter; the overlay paints it only once the
    /// hover delay measured from [`AppState::tooltip_since`] has elapsed.
    pub tooltip: Option<String>,
    /// When the hovered control's hover began, on the executor's clock, so
    /// the overlay and the tests read one time source.
    pub tooltip_since: Option<std::time::Instant>,
    pub tooltip_cooldown_until: Option<std::time::Instant>,
    /// Tool-rail button under the pointer, if any. The rail resolves its icon
    /// tint from this because `Icon` reads its own colour field at build time.
    pub hovered_tool: Option<ToolId>,
    /// The open Resize Canvas dialog, if any.
    pub resize_canvas: Option<ResizeSession>,
    /// Performance settings readout, refreshed when the dialog opens or a
    /// choice changes.
    pub performance: PerformanceSnapshot,
    /// The GPU viewport is healthy this frame; the About dialog reports it.
    pub gpu_viewport_active: bool,
}

impl AppState {
    /// Export and Print keep dropdown flags outside `active_dialog`. Clear them on
    /// every terminal path so overlay ownership and the next open start closed.
    pub(crate) fn clear_dialog_transient_selectors(&mut self) {
        self.num_field = None;
        self.open_select = None;
        self.export_format_open = false;
        self.print.paper_open = false;
        self.print.unit_open = false;
        self.print.printer_open = false;
    }

    /// Open a modal: floating popovers must not paint above it.
    pub(crate) fn open_dialog(&mut self, dialog: DialogId) {
        self.clear_transient_popovers();
        self.active_dialog = Some(dialog);
    }

    /// Close every transient popover/menu before a tab switch or close.
    pub(crate) fn clear_transient_popovers(&mut self) {
        self.open_menu = None;
        self.open_select = None;
        self.more_open = false;
        self.context_menu = None;
        self.layer_context_menu = None;
        self.brush_menu = None;
        self.selection_flyout_open = false;
        self.stroke_popover_open = false;
        self.fill_popover_open = false;
        self.text_stroke_popover_open = false;
        self.layers_opacity_open = false;
        self.crop.ratio_open = false;
        self.crop.unit_open = false;
        self.clear_dialog_transient_selectors();
    }
    /// An overlay owns the pointer, so the canvas must not keep a hover cursor
    /// after the pointer stops moving.
    pub fn overlay_owns_canvas(&self) -> bool {
        self.active_dialog.is_some()
            || self.open_menu.is_some()
            || self.open_select.is_some()
            || self.more_open
            || self.context_menu.is_some()
            || self.layer_context_menu.is_some()
            || self.selection_flyout_open
            || self.stroke_popover_open
            || self.fill_popover_open
            || self.text_stroke_popover_open
            || self.layers_opacity_open
            || self.crop.ratio_open
            || self.crop.unit_open
            || self.brush_menu.is_some()
            || self.export_format_open
            || self.loading.is_some()
    }

    /// A modal or loading gate blocks every slider except the one its dialog owns.
    pub(crate) fn slider_target_allowed(&self, target: SliderTarget) -> bool {
        if self.loading.is_some() {
            return false;
        }
        match self.active_dialog {
            None if target == SliderTarget::NavigatorZoom => self.has_document,
            None => true,
            Some(DialogId::Export) => target == SliderTarget::ExportQuality,
            Some(DialogId::Print) => target == SliderTarget::PrintScale,
            Some(_) => false,
        }
    }

    /// The outline state the stroke controls act on: selected shape, else default.
    pub fn effective_shape_stroke(&self) -> bool {
        self.selected_shape
            .as_ref()
            .map_or(self.shape_stroke, |params| params.stroke.enabled)
    }

    /// The handle a track takes so it can be tabbed to and stepped with arrows.
    pub fn slider_focus_for(&self, target: SliderTarget) -> Option<gpui_kit::FocusHandle> {
        self.focus.sliders.get(target.index()).cloned()
    }

    /// How many New Document text fields exist, so the focus table is built
    /// once and the tab order is checkable.
    pub const NEW_DOCUMENT_FIELD_COUNT: usize = 3;
    /// How many Resize Canvas size fields exist.
    pub const RESIZE_FIELD_COUNT: usize = 2;

    /// A field's slot in `AppState::new_document_field_foci`, spelled out
    /// rather than read from the enum order, so adding a variant cannot
    /// silently point a field at another field's handle.
    pub fn new_document_field_index(field: NewDocField) -> usize {
        match field {
            NewDocField::Name => 0,
            NewDocField::Width => 1,
            NewDocField::Height => 2,
        }
    }

    /// The handle a New Document field takes so Tab can reach it.
    pub fn new_document_field_focus(&self, field: NewDocField) -> Option<gpui_kit::FocusHandle> {
        self.focus
            .new_document_fields
            .get(Self::new_document_field_index(field))
            .cloned()
    }

    /// The handle a Resize Canvas size field takes so Tab can reach it.
    pub fn resize_field_focus(&self, index: u8) -> Option<gpui_kit::FocusHandle> {
        self.focus.resize_fields.get(usize::from(index)).cloned()
    }

    /// The handle one inline numeric field takes so Tab can reach it. The id is
    /// spelled out rather than read off a shared handle, so renaming a field
    /// cannot point it at another field's handle. Traversal order comes from
    /// the view tree, not from the id list. The list lives beside the edits
    /// that own those ids, in `crate::app::num_field`.
    pub fn num_field_focus_for(&self, id: &str) -> Option<gpui_kit::FocusHandle> {
        crate::app::num_field::NUM_FIELD_IDS
            .iter()
            .position(|entry| *entry == id)
            .and_then(|index| self.focus.num_fields.get(index))
            .cloned()
    }

    /// The fresh-launch state: no document, and none of the demo layer
    /// projection that [`Default::default`] carries for tests.
    pub(crate) fn empty() -> Self {
        Self {
            has_document: false,
            layers: Vec::new(),
            selected_layers: Vec::new(),
            layer_flags: Vec::new(),
            document_name: "Untitled".into(), // i18n-exempt: unsaved-document label
            ..Default::default()
        }
    }

    /// Move the row `from_id` so it sits at `to_id`'s current index.
    ///
    /// Both ids must exist; unknown ids leave the order untouched and return
    /// `false`. `from_id == to_id` is a no-op success. Moving 0 onto 2 in
    /// `[0, 1, 2]` yields `[1, 2, 0]`.
    pub fn move_layer(&mut self, from_id: u64, to_id: u64) -> bool {
        let Some(from_idx) = self.layers.iter().position(|l| l.id == from_id) else {
            return false;
        };
        let Some(to_idx) = self.layers.iter().position(|l| l.id == to_id) else {
            return false;
        };
        if from_idx == to_idx {
            return true;
        }
        let row = self.layers.remove(from_idx);
        self.layers.insert(to_idx, row);
        true
    }
}

// ── tests ─────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests;
