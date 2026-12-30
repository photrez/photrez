/// Which colour an open picker edits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorTarget {
    Foreground,
    Background,
    /// The text bar's swatch: the selected text layer's colour in edit mode,
    /// the paint foreground in draw mode.
    Text,
    /// The shape bar's stroke popover; choosing a colour also enables the
    /// outline.
    ShapeStroke,
    /// The shape bar's fill swatch: the selected shape's fill in edit mode,
    /// the paint foreground otherwise; choosing also forces a solid fill.
    ShapeFill,
    /// The text bar's stroke popover; edits the selected text layer in edit
    /// mode and the next-text stroke colour otherwise.
    TextStroke,
}

/// Which option-bar slider a pointer drag or key press drives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SliderTarget {
    Tolerance,
    TextStrokeWidth,
    /// The brush/eraser right-click menu's Size track.
    BrushMenuSize,
    BrushMenuHardness,
    BrushMenuStrength,
    /// The Export dialog's quality track.
    ExportQuality,
    /// The Adjustments panel's Bright/Contrast/Saturate tracks,
    /// -100..=100 centred.
    AdjustmentBrightness,
    AdjustmentContrast,
    AdjustmentSaturation,
    /// The Print dialog's Scale track, 10..=400 %.
    PrintScale,
    /// The Properties panel's opacity track, 0..=100 % of the layer.
    LayerOpacity,
    /// The Layers header's opacity popover track, 0..=100 % of the layer.
    LayersHeaderOpacity,
    /// The Crop bar's straighten track, -45..=45 degrees.
    CropStraighten,
    /// The Brush/Eraser bar's wide Size track.
    BrushBarSize,
    /// The Navigator's zoom track, 5..=400 %.
    NavigatorZoom,
}

impl SliderTarget {
    /// How many tracks exist, so the focus table can be built once and checked.
    pub const COUNT: usize = 15;

    /// The track's slot in `AppState::slider_foci`. Spelled out rather than
    /// derived from the enum order, so adding a variant cannot silently point a
    /// host at another track's handle.
    pub const fn index(self) -> usize {
        match self {
            SliderTarget::Tolerance => 0,
            SliderTarget::TextStrokeWidth => 1,
            SliderTarget::BrushMenuSize => 2,
            SliderTarget::BrushMenuHardness => 3,
            SliderTarget::BrushMenuStrength => 4,
            SliderTarget::ExportQuality => 5,
            SliderTarget::AdjustmentBrightness => 6,
            SliderTarget::AdjustmentContrast => 7,
            SliderTarget::AdjustmentSaturation => 8,
            SliderTarget::PrintScale => 9,
            SliderTarget::LayerOpacity => 10,
            SliderTarget::CropStraighten => 11,
            SliderTarget::BrushBarSize => 12,
            SliderTarget::LayersHeaderOpacity => 13,
            SliderTarget::NavigatorZoom => 14,
        }
    }
}

/// Which control of the picker a pointer drag drives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PickerArea {
    Sv,
    Hue,
}

/// Which text field in the Color Picker currently owns keyboard input.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorPickerField {
    H,
    S,
    B,
    R,
    G,
    Blue,
    Hex,
}

impl ColorPickerField {
    pub const ALL: [Self; 7] = [
        Self::H,
        Self::S,
        Self::B,
        Self::R,
        Self::G,
        Self::Blue,
        Self::Hex,
    ];

    pub const fn channel_index(self) -> Option<usize> {
        match self {
            Self::H => Some(0),
            Self::S => Some(1),
            Self::B => Some(2),
            Self::R => Some(3),
            Self::G => Some(4),
            Self::Blue => Some(5),
            Self::Hex => None,
        }
    }

    pub const fn from_channel_index(index: usize) -> Option<Self> {
        match index {
            0 => Some(Self::H),
            1 => Some(Self::S),
            2 => Some(Self::B),
            3 => Some(Self::R),
            4 => Some(Self::G),
            5 => Some(Self::Blue),
            _ => None,
        }
    }

    pub const fn max_value(self) -> u32 {
        match self {
            Self::H => 360,
            Self::S | Self::B => 100,
            Self::R | Self::G | Self::Blue => 255,
            Self::Hex => 0,
        }
    }

    pub const fn step_tab(self, backward: bool) -> Self {
        let index = match self {
            Self::H => 0,
            Self::S => 1,
            Self::B => 2,
            Self::R => 3,
            Self::G => 4,
            Self::Blue => 5,
            Self::Hex => 6,
        };
        let next = if backward {
            (index + 6) % 7
        } else {
            (index + 1) % 7
        };
        Self::ALL[next]
    }
}

/// One open colour-picker session with live HSV, original revert colour, and editable buffers.
#[derive(Clone, Debug, PartialEq)]
pub struct ColorPickerSession {
    pub target: ColorTarget,
    pub hsv: crate::palette::Hsv,
    pub original: [u8; 4],
    pub hex: crate::text_edit::TextEditBuffer,
    pub channels: [crate::text_edit::TextEditBuffer; 6],
    pub active_field: Option<ColorPickerField>,
    /// The uncommitted drag colour: core is written once on release or OK.
    pub preview: Option<[u8; 4]>,
    /// The drag colour already written to core on release, if any.
    pub last_committed: Option<[u8; 4]>,
}

impl ColorPickerSession {
    pub fn channel_values_for_hsv(hsv: crate::palette::Hsv) -> [String; 6] {
        let rgb = crate::palette::hsv_to_rgb(hsv);
        [
            format!("{:.0}", hsv.h),
            format!("{:.0}", hsv.s * 100.0),
            format!("{:.0}", hsv.v * 100.0),
            rgb[0].to_string(),
            rgb[1].to_string(),
            rgb[2].to_string(),
        ]
    }

    pub fn channel_buffers_for_hsv(
        hsv: crate::palette::Hsv,
    ) -> [crate::text_edit::TextEditBuffer; 6] {
        Self::channel_values_for_hsv(hsv).map(crate::text_edit::TextEditBuffer::new_selected)
    }
}

/// One in-flight inline numeric edit. Valid keystrokes commit live; Escape
/// restores `original`; an empty buffer holds without committing.
#[derive(Clone, Debug, PartialEq)]
pub struct NumFieldSession {
    pub id: &'static str,
    pub edit: crate::text_edit::TextEditBuffer,
    pub original: String,
    pub dirty: bool,
    pub applied_live: bool,
}

/// One in-flight text edit (`TextEditor` overlay). The layer content is
/// committed on exit; while editing only this buffer changes and the style
/// snapshot keeps the overlay's live text on the layer's own metrics.
#[derive(Clone, Debug, PartialEq)]
pub struct TextEditSession {
    pub layer_id: String,
    pub doc_x: f64,
    pub doc_y: f64,
    pub content: String,
    pub data: photrez_core::document::layer_params::TextData,
    pub original_data: photrez_core::document::layer_params::TextData,
    pub insert_index: Option<usize>,
    /// Caret byte offset into `content`, always on a char boundary.
    pub caret: usize,
    /// Selection anchor byte offset; `None` when nothing is selected.
    pub selection_anchor: Option<usize>,
    /// Rasterized preview size in document pixels, refreshed per keystroke.
    pub preview: (u32, u32),
    /// A session that created its layer discards that draft on cancel. A
    /// session that re-edits an existing layer only drops the buffer.
    pub delete_on_cancel: bool,
    /// In-field typing history. Ctrl+Z inside the editor walks these buffers,
    /// not the document history.
    pub undo_stack: Vec<String>,
    pub redo_stack: Vec<String>,
}

/// The autosave status the footer dot and copy read.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum AutosaveStatus {
    #[default]
    Idle,
    Saving,
    Saved,
    Error,
}

/// One row in the History panel, projected from the document's unified core
/// history. Row index 0 is the initial "Open" state (cursor 0); entry `i`
/// maps to cursor `i + 1`.
#[derive(Clone, Debug, PartialEq)]
pub struct HistoryRow {
    pub label: String,
    pub applied: bool,
    pub current: bool,
}

/// The transform HUD modes: a live pointer HUD during a Move/resize/
/// rotate session, or the Alt+Right brush size/hardness readout.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum HudMode {
    Move,
    Resize,
    Rotate,
    Brush,
}

/// Values painted by the on-canvas HUD. `x`/`y` are window coordinates;
/// `a`/`b` carry the mode's two numbers (move deltas, W/H, angle/0, size/hard%.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HudInfo {
    pub mode: HudMode,
    pub x: f32,
    pub y: f32,
    pub a: f64,
    pub b: f64,
    pub scale_percent: f64,
    pub snap: bool,
}

/// The gradient's floating DIST/ANGLE card, positioned at the drag end.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GradientBadge {
    /// Window-space pointer position.
    pub x: f32,
    pub y: f32,
    /// Rounded document distance and one-decimal degrees.
    pub distance: f64,
    pub angle: f64,
}

/// Toast severity: dedup identity and dismissal timing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ToastSeverity {
    #[default]
    Info,
    Warn,
    Error,
}

/// One live toast: its id, message and severity.
#[derive(Clone, Debug, PartialEq)]
pub struct Toast {
    pub id: u64,
    pub message: String,
    pub severity: ToastSeverity,
}
