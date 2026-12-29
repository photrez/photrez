//! # app - the root Entity
//!
//! Owns: construction of the application's services and the state handed down
//! to `views/` (dependency injection). It is the only module allowed to know
//! the concrete wiring of `services/`.
//!
//! Must not own: canvas painting (`display/`), pointer policy (`input_policy/`), or
//! any document logic - document truth lives in `photrez-core` and is reached
//! in-process through the bridge below.

use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::{
    AppContext, Bounds, Context, Entity, IntoElement, KeyBinding, Pixels, Point, Render,
    RenderImage, Subscription, Window, WindowBounds,
};
use photrez_core::document::content::LayerType;

use crate::display::canvas_bridge::{
    Camera, CanvasImage, CanvasOverlay, CheckerCache, GradientLine, TransformFrame,
    thumbnail_image_from_grid,
};
use crate::display::gpu_viewport::{GpuPresent, GpuViewport};
use crate::services;
use crate::services::document::LoadedDocument;
use crate::services::file_io::{FileIo, LocalFileIo};
use crate::services::print::{PrintDispatch, PrintService};
use crate::services::session::SessionRegistry;
use crate::services::settings::{FileSettings, SettingsStore};
use crate::services::window_state::{self, WindowGeometry};
use crate::state::{AppState, DialogId, ToolId};
use crate::views::workspace;
use layer_projection::LayerThumbCache;

mod apply_adjustment;
mod autosave;
pub(crate) mod brush_menu;
pub(crate) mod color_picker;
mod commands;
mod crop;
pub(crate) mod cross_doc;
pub(crate) mod cursor;
mod documents;
mod ring_overlay;
pub(crate) use canvas_input::canvas_doc_coords_free;
mod canvas_input;
mod canvas_refresh;
mod drop;
mod edge_scroll;
pub(crate) mod font_picker;
mod heavy_ops;
mod history;
mod layer_marquee;
mod layer_menu;
mod layer_nav;
mod layer_projection;
mod layer_tab;
mod layers;
mod loading;
mod locale;
#[cfg(feature = "input-measurement")]
pub mod measurement;
mod new_document;
pub(crate) mod num_field;
mod open;
mod overlay;
mod performance;
mod recents;
mod rename;
mod resize;
mod select;
mod selection;
mod slider;
mod startup;
mod status;
mod tab_hover;
mod test_accessors;
pub(crate) mod text;
mod toasts;
pub(crate) mod tool_settings;
mod tooltips;
mod transform_align;
mod transform_display;
pub(crate) mod transform_geometry;
mod transform_hit;
mod transform_move;
mod viewport;
mod viewport_cache;
pub(crate) mod win_resource;
pub(crate) mod window_icon;

pub(crate) use canvas_input::{FillBackgroundAction, FillForegroundAction};
pub(crate) use commands::{
    PRINT_PAPERS, active_print_papers, max_print_margin_mm, oriented_paper_mm, selected_print_paper,
};
pub(crate) use layers::{
    BLEND_MODES, DuplicateLayerAction, FlattenDocumentAction, MergeLayerDownAction, NewLayerAction,
    SelectAllLayersAction, StampVisibleAction, blend_label,
};
pub(crate) use selection::{
    CopySelectionAction, CutSelectionAction, DeselectAction, InvertSelectionAction,
    PasteSelectionAction, SelectAllAction,
};
pub(crate) use tooltips::TOOLTIP_DELAY;
pub(crate) use viewport::{
    ActualSizeAction, FitToScreenAction, ZoomInAction, ZoomOutAction, ZoomToSelectionAction,
};
pub(crate) use viewport::{NAV_ZOOM_MAX, NAV_ZOOM_MIN};

/// The Save command. Bound to `ctrl-s` in [`App::new_inner`] and handled on
/// the root element, so it works wherever the shell has focus.
#[derive(Clone, PartialEq, Debug, Default, gpui_kit::Action)]
#[action(namespace = photrez, no_json)]
pub(crate) struct SaveDocument;

/// The Print command. Bound to `ctrl-p` with the same window-global handling
/// as Save.
#[derive(Clone, PartialEq, Debug, Default, gpui_kit::Action)]
#[action(namespace = photrez, no_json)]
pub(crate) struct PrintDocument;

/// Open a project or import a raster image.
#[derive(Clone, PartialEq, Debug, Default, gpui_kit::Action)]
#[action(namespace = photrez, no_json)]
pub(crate) struct OpenDocument;

/// Save the active document to a path chosen in the platform dialog.
#[derive(Clone, PartialEq, Debug, Default, gpui_kit::Action)]
#[action(namespace = photrez, no_json)]
pub(crate) struct SaveDocumentAs;

/// Write the active composite to a flat image chosen in the platform dialog.
#[derive(Clone, PartialEq, Debug, Default, gpui_kit::Action)]
#[action(namespace = photrez, no_json)]
pub(crate) struct ExportDocument;

/// Close the active document, prompting when it has unsaved changes.
#[derive(Clone, PartialEq, Debug, Default, gpui_kit::Action)]
#[action(namespace = photrez, no_json)]
pub(crate) struct CloseDocument;

/// Open the New Document dialog. Bound to `ctrl-n`, the shortcut the File
/// menu advertises for the same row.
#[derive(Clone, PartialEq, Debug, Default, gpui_kit::Action)]
#[action(namespace = photrez, no_json)]
pub(crate) struct NewDocumentAction;

/// View > Toggle Side Panels (`view.toggle-side-panels`), bound to
/// Ctrl+Shift+P, the same chord as its menu row.
#[derive(Clone, PartialEq, Debug, Default, gpui_kit::Action)]
#[action(namespace = photrez, no_json)]
pub(crate) struct ToggleSidePanelsAction;

/// A drag-resize produces a bounds change per pixel of movement; the geometry
/// file is rewritten at most this often while that is happening. The settle
/// points (focus loss, quit) always write, so the final position is never lost.
const WRITE_INTERVAL: Duration = Duration::from_millis(500);

pub(crate) struct ActiveDocument {
    pub(crate) doc_id: String,
    canvas: CanvasImage,
    /// The full-resolution tile cache lags the core after a large edit. The
    /// viewport projection paints the current pixels until a reader needs the
    /// exact base tiles again.
    canvas_stale: bool,
    /// `None` means the view still follows the live fit (first open), exactly
    /// the first-open refit; a concrete camera survives resize and is
    /// what the session writes back into the `.ptz` viewport.
    camera: Option<Camera>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum CloseIntent {
    Document { doc_id: String },
    Tab { doc_id: String },
    Window { doc_id: String },
}

impl CloseIntent {
    fn doc_id(&self) -> &str {
        match self {
            Self::Document { doc_id } | Self::Tab { doc_id } | Self::Window { doc_id } => doc_id,
        }
    }
}

/// Registers bundled fonts and reports a missing UI face instead of hiding fallback.
pub fn load_fonts(cx: &mut gpui_kit::App) {
    let family = crate::components::ui::FONT_UI;
    gpui_kit::component::Theme::global_mut(cx).font_family = family.into();
    match cx
        .text_system()
        .add_fonts(vec![Cow::Borrowed(crate::INTER)])
    {
        Err(error) => eprintln!("photrez: FAILED to register bundled fonts: {error:#}"),
        Ok(()) => {
            let names = cx.text_system().all_font_names();
            if names.iter().any(|name| name.trim() == family) {
                eprintln!(
                    "photrez: {family} registered ({} families visible)",
                    names.len()
                );
            } else {
                eprintln!(
                    "photrez: WARNING - {family} not found after registration. \
                     DirectWrite sees {names:?}"
                );
            }
        }
    }
}

/// Root entity — the window's single GPUI root.
///
/// Live color-picker canvas override for Text and Shape layers without core history writes.
#[derive(Clone, Debug)]
pub(crate) enum ColorPickerLayerPreview {
    Text {
        layer_id: String,
        committed: photrez_core::document::layer_params::TextData,
        draft: photrez_core::document::layer_params::TextData,
    },
    Shape {
        layer_id: String,
        draft: photrez_core::document::layer_params::ShapeParams,
    },
}

/// Holds the `AppState` that drives every region of the shell. A launch starts
/// from the empty state.
pub struct App {
    pub(crate) state: Entity<AppState>,
    pub(crate) canvas_focus_handle: gpui_kit::FocusHandle,
    /// Focus target for the Resize Canvas prompt.
    resize_focus: gpui_kit::FocusHandle,
    /// Focus target for the New Document dialog's form keys.
    new_document_focus: gpui_kit::FocusHandle,
    /// Focus target for the generic dialog chrome (Escape dismisses a dialog
    /// that has no field of its own to focus).
    pub(crate) dialog_focus: gpui_kit::FocusHandle,
    /// The focus to give back when a dialog closes. Twelve paths set
    /// `active_dialog` to none and none is a choke point, so the transition is
    /// watched in render rather than in each of them.
    shell_focus_before_dialog: Option<gpui_kit::FocusHandle>,
    /// The active dialog on the previous frame. The identity is tracked, not
    /// only presence, because one dialog can replace another without closing.
    dialog_was: Option<DialogId>,
    /// Focus targets for the Layers and History tabs. Both are
    /// tab stops with the `LayersPanel` key context, so Arrow keys cycle
    /// between them from either strip.
    pub(crate) layers_tab_focus: gpui_kit::FocusHandle,
    pub(crate) history_tab_focus: gpui_kit::FocusHandle,
    /// A New Document dialog opened by a shortcut; the next render focuses it
    /// because a window-global action has no `Window` to focus with.
    pending_new_document_focus: bool,
    pending_canvas_focus: bool,
    text_stroke_drag: Option<(String, photrez_core::document::layer_params::TextData, f64)>,
    move_nudge_burst: Option<(std::time::Instant, String, Vec<String>, u64)>,
    crop_nudge_burst: Option<std::time::Instant>,
    color_picker_layer_preview: Option<ColorPickerLayerPreview>,
    paint_as_is_adjustments: std::collections::HashSet<(String, String, i32, i32, i32)>,
    /// Focus target for the colour picker's hex field and keys.
    pub(crate) picker_focus: gpui_kit::FocusHandle,
    pub(crate) active_document: Option<ActiveDocument>,
    /// GPU viewport state: the backend, its device generation and the last
    /// frame's health. The renderer resolves from `PHOTREZ_GPU_VIEWPORT`, the
    /// stored preference, then the platform default (Auto on Windows).
    pub(crate) gpu_viewport: GpuViewport,
    /// Open-document tab order and per-document camera (the viewport is
    /// session state, restored when the tab becomes active again).
    document_tabs: Vec<String>,
    tab_cameras: HashMap<String, Option<Camera>>,
    /// Layer thumbnails aligned with the projected layer rows.
    layer_thumbs: Vec<Option<Arc<RenderImage>>>,
    /// Per-layer thumbnail cache keyed by `(doc_id, layer_id)`.
    layer_thumb_cache: LayerThumbCache,
    /// Bounded low-resolution Navigator preview, rebuilt off the window thread.
    navigator_preview: Option<crate::display::canvas_bridge::NavigatorPreview>,
    /// The `(doc_id, history_version)` the preview is built for or shows.
    navigator_preview_key: Option<(String, u64)>,
    navigator_preview_generation: u64,
    /// A multi-step history jump queues one preview for its final state only.
    navigator_preview_suspended: bool,
    /// Recently opened project paths, newest first.
    recent_files: Vec<PathBuf>,
    /// Paths from the current OS file drag, between Entered and Submit.
    dropped_paths: Vec<PathBuf>,
    /// Window position of the current OS file drag, so a drop onto the canvas
    /// can center the imported layers on the cursor.
    dropped_position: Option<Point<Pixels>>,
    /// The live crop frame move/resize drag.
    crop_drag: Option<crop::CropDrag>,
    /// The live Move-tool empty-canvas layer marquee.
    move_marquee: Option<layer_marquee::MoveMarquee>,
    /// The live Move-tool transform drag.
    transform_drag: Option<transform_move::TransformDrag>,
    /// The live Selection-tool rotation of the committed selection.
    selection_rotation_drag: Option<canvas_input::SelectionRotationDrag>,
    /// The live Selection-tool resize of the committed selection.
    selection_resize_drag: Option<canvas_input::SelectionResizeDrag>,
    /// The live Selection-tool translation of the committed selection.
    selection_move_drag: Option<canvas_input::SelectionMoveDrag>,
    /// The byte offset a drag inside the in-place text editor started from.
    text_edit_drag_anchor: Option<usize>,
    /// Selection transform mode (Ctrl+T): paints the eight
    /// resize handles and the rotate pin, and arms the pin drag.
    selection_edit_mode: bool,
    group_transform_drag: Option<transform_move::GroupTransformDrag>,
    /// In-flight eased camera move for a discrete zoom action.
    zoom_anim: Option<viewport::ZoomAnim>,
    pending_transform_drag_update: Option<transform_move::TransformDragUpdate>,
    transform_drag_frame_pending: bool,
    transform_drag_frame_generation: u64,
    /// Downsampled layer buffers shared by the transform and slider previews,
    /// keyed by document, layer, pixel epoch and display scale. Gesture
    /// start/end drops overlays only, so the buffers survive a drag.
    viewport_cache: viewport_cache::ViewportCache,
    /// A slider drag value waiting for the next frame. The first move of a
    /// frame applies now; moves that arrive before that render coalesce
    /// into one apply through the frame callback.
    pending_slider_update: Option<slider::PendingSliderUpdate>,
    slider_frame_pending: bool,
    slider_frame_generation: u64,
    /// Latest slider value whose preview is queued or running. The job
    /// carries its own generation so stale completions never repaint.
    slider_preview_next: Option<slider::PendingSliderUpdate>,
    slider_preview_job_active: bool,
    slider_preview_job_generation: u64,
    /// Downscaled raster stack for the live slider drag, built on the first
    /// move and dropped on pointer-up when the exact value commits.
    slider_preview: Option<slider::SliderPreview>,
    /// The slider drag is previewed through the GPU constant buffer; core is
    /// written once on release.
    gpu_slider_preview: bool,
    /// Latest value shown as a preview during the drag; committed to core
    /// once on pointer-up.
    last_slider_preview_update: Option<slider::PendingSliderUpdate>,
    /// Last 120 draw durations for the dev frame readout. The sampler exists
    /// only with the measurement feature, which enables the GPUI profiler.
    #[cfg(feature = "input-measurement")]
    frame_samples: std::collections::VecDeque<Duration>,
    /// Profiler ring the drill readout drains each render.
    #[cfg(feature = "input-measurement")]
    frame_collector: gpui_kit::profiler::FrameTimingCollector,
    /// Active smart-guide lines while a transform snaps.
    snap_guides: Vec<crate::display::canvas_bridge::SmartGuide>,
    /// Last hovered canvas position (window coords) for crop cursors.
    hover_pos: Option<Point<Pixels>>,
    /// The window scale last rendered; the native ring raster uses it.
    window_scale: f32,
    /// The native ring window owns the pointer; the painted ring is hidden.
    native_ring_active: bool,
    /// GPUI must keep the system pointer hidden while Photrez paints the cursor.
    system_pointer_hidden: bool,
    last_cursor: crate::input_policy::CursorPolicy,
    /// Edge auto-scroll state: holding the pointer near a canvas edge pans
    /// the view while a drag is in flight.
    edge_pointer: Option<Point<Pixels>>,
    edge_scroll_active: bool,
    edge_scroll_generation: u64,
    edge_scroll_task: Option<gpui_kit::Task<()>>,
    /// The window geometry seen on the last frame. `render` is the one place
    /// handed a live window every frame, so it is where the geometry is
    /// sampled; the observers below only decide when it is written.
    live: Option<WindowGeometry>,
    /// The record already on disk, and when it was written: unchanged geometry
    /// is never rewritten and a drag-resize is throttled by [`WRITE_INTERVAL`].
    saved: Option<WindowGeometry>,
    saved_at: Option<Instant>,
    /// Where the record goes. `None` (no config directory) disables persistence
    /// without disabling the window.
    settings: Option<FileSettings>,
    /// The renderer choice as resolved at startup or from Settings.
    gpu_mode: photrez_gpu::ViewportMode,
    /// One byte cap shared by every tab's history and derived caches.
    memory_limit_bytes: u64,
    /// The stored manual cap in MiB; `None` is `Auto`.
    memory_limit_mb: Option<u32>,
    /// Pixel-history depth applied to every open document.
    history_states: usize,
    /// The open document lives here, not in the view state: the session owns
    /// the loaded core document and its save/dirty lifecycle.
    pub(crate) sessions: SessionRegistry,
    /// Last accessibility snapshot: ((document id, instance generation,
    /// selection key) at capture, tree JSON). The selection key changes
    /// with the active layer, so a tree painted for one layer is never
    /// served beside another layer's id.
    #[cfg(feature = "agent-bridge")]
    pub(crate) a11y_snapshot: Option<(Option<A11yOwner>, String)>,
    /// The document identity of the previous render. GPUI reports the last
    /// completed frame's tree, so that identity produced the tree read now.
    #[cfg(feature = "agent-bridge")]
    a11y_tree_owner: Option<Option<A11yOwner>>,
    /// Whether assistive technology was active when the snapshot was captured.
    #[cfg(feature = "agent-bridge")]
    pub(crate) a11y_active: bool,
    /// Opt-in live bridge. `None` means no listener exists at all.
    #[cfg(feature = "agent-bridge")]
    pub(crate) bridge: Option<crate::agent_bridge::Bridge>,
    /// UI task that drains bridge requests on the app thread.
    #[cfg(feature = "agent-bridge")]
    pub(crate) bridge_task: Option<gpui_kit::Task<()>>,
    /// A consent prompt the startup bridge installed while Recovery was open.
    /// It is shown once that dialog closes, never over the recovery choice.
    #[cfg(feature = "agent-bridge")]
    pending_bridge_consent: bool,
    /// The file boundary that opened the active document. Save writes through
    /// the same boundary, so an unapproved path cannot become a save target.
    file_io: Option<Arc<dyn FileIo>>,
    /// Display textures retired by a document swap. `render` is the next place
    /// a window exists, so it releases them there.
    retired_textures: Vec<Arc<RenderImage>>,
    /// The live Shape drag preview image, rebuilt only when its rect or params change.
    shape_preview_cache: Option<(
        crate::display::canvas_bridge::ShapePreviewKey,
        Arc<RenderImage>,
    )>,
    /// One background exact composite at a time; later refresh requests
    /// supersede it and stale completions are ignored by version.
    canvas_refresh_active: bool,
    canvas_refresh_generation: u64,
    projection_cache: Option<std::sync::Arc<canvas_refresh::ProjectionCache>>,
    projection_key: Option<canvas_refresh::ProjectionKey>,
    projection_generation: u64,
    crop_preview_displayed_key: Option<canvas_refresh::CropPreviewKey>,
    crop_preview_running: Option<canvas_refresh::CropPreviewKey>,
    crop_preview_failed: Option<canvas_refresh::CropPreviewKey>,
    crop_preview_cache_generation: u64,
    #[cfg(test)]
    crop_preview_test_gate: Option<futures::channel::oneshot::Receiver<()>>,
    /// Identifies the live loading overlay so stale progress watchers stop.
    loading_generation: u64,
    /// Identifies the newest background pixel job; older completions drop.
    heavy_op_generation: u64,
    /// Per-layer paint generation so a slower older job never beats a newer one.
    paint_job_generations: HashMap<(String, String), u64>,
    /// Active background jobs keeping `state.heavy_op` visible until all finish.
    heavy_ops_active: Vec<(u64, &'static str)>,
    /// The document handed to a background command; its session is out of the registry meanwhile.
    document_job: Option<heavy_ops::DocumentJob>,
    /// The last composed GPU frame per document, kept so a busy handoff still paints.
    last_gpu_present: Option<(String, GpuPresent)>,
    /// The live brush stroke merged over canonical tiles for the GPU frame.
    stroke_preview: Option<heavy_ops::StrokePreviewGrid>,
    /// The print boundary. Production uses the native print service; tests
    /// inject a recorder so the caller is provable without a printer.
    print_backend: Arc<dyn PrintDispatch>,
    /// The next render removes the window after a confirmed close request.
    pending_window_close: bool,
    pending_close: Option<CloseIntent>,
    /// In-flight canvas gesture state (brush chain; later tools join here).
    input: crate::input_policy::InputState,
    /// App-local pixel clipboard (the in-memory selection buffer).
    clipboard: Option<selection::ClipboardImage>,
    /// Brush tip keyed by size/hardness/colour; see `BrushTipCache`.
    brush_tips: crate::input_policy::BrushTipCache,
    /// Per-stroke pointer smoothing (`PaintSmoother`).
    paint_smoother: canvas_input::PaintSmoother,
    /// Shift-held brush drag: `Some(true)` locks to the horizontal axis,
    /// `Some(false)` to the vertical one, `None` before the 5px threshold.
    brush_axis_lock: Option<bool>,
    /// The stroke start in document and screen space, for the Shift axis lock.
    brush_stroke_start: Option<(f64, f64)>,
    brush_stroke_start_screen: Option<(f32, f32)>,
    /// Where the last committed brush stroke ended, for Shift-click continuity.
    brush_anchor: Option<canvas_input::BrushAnchor>,
    /// A brush preview waiting for the next frame. The first move of a frame
    /// pushes now; moves that arrive before that render coalesce into one
    /// flush through the frame callback.
    pending_brush_preview: bool,
    brush_preview_frame_pending: bool,
    brush_preview_frame_generation: u64,
    /// The target layer's pixel epoch when the stroke began. A different epoch
    /// at commit means the seeded tiles are stale and the stroke rebuilds.
    brush_target_epoch: Option<u64>,
    /// Alt is held over a brush/eraser drag: sample the foreground colour
    /// instead of painting.
    alt_sampling: bool,
    /// Left-drag on the canvas while the non-modal Color Picker is open samples pixels live.
    picker_canvas_sampling: bool,
    /// Alt+Right brush adjustment drag: the size/hardness at pointer-down.
    brush_adjust: Option<canvas_input::BrushAdjust>,
    /// The canvas hitbox that currently owns the captured pointer. Shared with
    /// the custom pointer surface, whose hitbox id changes every frame.
    canvas_capture: Rc<Cell<Option<gpui_kit::HitboxId>>>,
    /// The color-picker surface and hitbox that own the captured pointer.
    color_picker_capture: Rc<Cell<Option<(crate::state::PickerArea, gpui_kit::HitboxId)>>>,
    /// The laid-out canvas bounds, published by the display seam and read by
    /// the camera actions and pointer mapping.
    canvas_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// Screen-space checkerboard reused across frames; rebuilt on resize only.
    checker_cache: Rc<RefCell<CheckerCache>>,
    /// The laid-out Navigator thumbnail bounds, published by its paint pass.
    navigator_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// Space is held over the canvas: the next drag pans instead of using the
    /// active tool (`usePanNavigation.isSpacePressed`).
    space_pressed: bool,
    /// Alt as the pointer last reported it, so a Move drag can show the clone
    /// cursor without a modifier event of its own.
    pointer_alt: bool,
    /// Shift/Control as the pointer last reported them, for hover suppression.
    pointer_modify: bool,
    /// The live space/middle-button pan drag.
    pan: Option<viewport::PanDrag>,
    /// An option-bar slider drag is in flight.
    slider_dragging: bool,
    /// The next-shape radius default before the open radius edit.
    shape_radius_before_edit: Option<f64>,
    print_margins_before_edit: Option<f64>,
    print_scale_before_edit: Option<(bool, u32)>,
    /// The drag targets layer opacity. A live write only supersedes this
    /// property; a pending brightness drag must still commit on release.
    slider_drag_opacity: bool,
    crop_straighten_document_id: Option<String>,
    /// A straighten drag already pushed its one history snapshot.
    crop_straighten_history_taken: bool,
    #[cfg(feature = "input-measurement")]
    measurement: measurement::InputMeasurement,
    /// A non-brush pointer drag waiting for pointer-up.
    pending_gesture: Option<crate::input_policy::PendingGesture>,
    panels_at_press: Option<select::OpenPanelsAtPress>,
    /// Held for the window's lifetime: dropping a subscription cancels it.
    _window_watch: Vec<Subscription>,
    /// Full-document composites performed for this window.
    #[cfg(test)]
    full_composites: Cell<usize>,
    /// Accepted brush previews for this window (multi-layer proof).
    #[cfg(test)]
    preview_pushes: Cell<usize>,
    /// Display updates that recomposited only a dirty region.
    #[cfg(test)]
    region_refreshes: Cell<usize>,
    /// Calls into the post-edit refresh seam.
    #[cfg(test)]
    refresh_after_edits: Cell<usize>,
    /// Raster layer buffers copied into the projection source cache.
    #[cfg(test)]
    projection_source_rebuilds: Cell<usize>,
    /// The auto-save loop; dropping the task cancels it.
    autosave_task: Option<gpui_kit::Task<()>>,
    /// Seconds between autosaves; `0` is Off.
    autosave_interval_secs: u64,
    /// One background autosave write owns the store until it reports back.
    autosave_in_flight: bool,
    /// The quit flush owns the store: a returning sweep must not record or drop.
    autosave_superseded: bool,
    autosave_cancel: Option<crate::state::CancelSlot>,
    /// Hover-to-switch while dragging a layer across document tabs: a
    /// one-shot 500 ms timer, dropped (cancelled) on any exit.
    tab_hover_task: Option<gpui_kit::Task<()>>,
    /// The tab the hover timer is armed for, if any.
    tab_hover_doc: Option<String>,
    /// The app-cache directory holding the autosave store, resolved once so
    /// the timer, the recovery prompt and the quit flush all use one answer.
    autosave_cache_root: Option<PathBuf>,
}

/// Route an action to this window's `App` entity from anywhere in the window.
///
/// GPUI's element-level action listeners only reach the focused node's
/// ancestry, so a shortcut with no focused control needs an app-level handler.
/// The weak entity keeps a dismissed window's handler inert.
fn register_global_action<A: gpui_kit::Action>(
    cx: &mut Context<App>,
    handler: impl Fn(&mut App, &A, &mut Context<App>) + 'static,
) {
    let weak_app = cx.weak_entity();
    gpui_kit::App::on_action(cx, move |action: &A, app_cx: &mut gpui_kit::App| {
        if let Some(app) = weak_app.upgrade() {
            app.update(app_cx, |app, cx| handler(app, action, cx));
        }
    });
}

/// A window-global shortcut that stands down during text, numeric or dialog input.
fn register_guarded_action<A: gpui_kit::Action>(
    cx: &mut Context<App>,
    handler: fn(&mut App, &A, &mut Context<App>),
) {
    register_global_action::<A>(cx, move |app, action, cx| {
        if app.shortcut_input_blocked(cx) {
            // An unhandled chord must reach the focused editor's key listener.
            cx.propagate();
            return;
        }
        handler(app, action, cx);
    });
}

/// A window-global shortcut that stands down while a modal or loading window owns input.
fn register_modal_guarded_action<A: gpui_kit::Action>(
    cx: &mut Context<App>,
    handler: fn(&mut App, &A, &mut Context<App>),
) {
    register_global_action::<A>(cx, move |app, action, cx| {
        if app.modal_input_active(cx) {
            cx.propagate();
            return;
        }
        handler(app, action, cx);
    });
}

impl App {
    fn remember_bounds(&mut self, window: &Window) {
        self.live = Some(restorable_geometry(window));
    }

    /// Compose the active document on the GPU for this frame, if the opt-in
    /// path is enabled and healthy. The returned texture is painted over the
    /// canvas; the CPU canvas is only rebuilt after a refusal.
    fn gpu_viewport_present(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<GpuPresent> {
        if !self.gpu_viewport.enabled() {
            return None;
        }
        // Keep the last frame drawable while a background command owns the session.
        if self.document_job.is_some() {
            if !self.gpu_viewport.can_reuse_cached_present() {
                self.last_gpu_present = None;
                return None;
            }
            let active = self
                .active_document
                .as_ref()
                .map(|document| document.doc_id.clone());
            return match (&self.last_gpu_present, active) {
                (Some((doc_id, present)), Some(active)) if doc_id == &active => {
                    Some(present.clone())
                }
                _ => None,
            };
        }
        // Recovery only follows the loss of a working GPU frame. Without this,
        // a permanently refused document would recompose its preview on every
        // render and request frames forever.
        let was_healthy = self.gpu_viewport.healthy();
        let bounds = match self.canvas_bounds.get() {
            Some(bounds) => bounds,
            None => {
                // The canvas publishes its bounds during paint, so a window
                // that idles right after opening needs one more frame before
                // the GPU viewport can size itself.
                if self.active_document.is_some() {
                    window.request_animation_frame();
                }
                return None;
            }
        };
        let doc_id = self.active_document.as_ref()?.doc_id.clone();
        self.gpu_viewport.set_document(&doc_id);
        // The canonical document is the size authority: the canvas can lag a
        // resize until its rebuild lands.
        let (doc_w, doc_h) = {
            let content = self
                .sessions
                .get(&doc_id)?
                .loaded_document()
                .content_snapshot();
            (
                content.width.max(1.0) as u32,
                content.height.max(1.0) as u32,
            )
        };
        let camera = self.effective_camera();
        let (page_x, page_y, page_w, page_h) = crate::display::canvas_bridge::camera_placement(
            bounds.size.width.into(),
            bounds.size.height.into(),
            doc_w as f32,
            doc_h as f32,
            camera,
        )?;
        let selected = self
            .state
            .read(cx)
            .paint_target_core_id
            .clone()
            .or_else(|| self.selected_layer(cx).ok().map(|(_, layer)| layer.id));
        // The text buffer is UI state: the GPU paints it in place of the edited layer.
        let font_preview = self.state.read(cx).font_preview.clone();
        let new_text_draft = self.state.read(cx).text_edit.as_ref().and_then(|session| {
            let insert_index = session.insert_index?;
            let mut data = session.data.clone();
            data.content = session.content.clone();
            if let Some(family) = font_preview.as_ref() {
                data.font_family = family.clone();
            }
            Some((
                session.layer_id.clone(),
                insert_index,
                session.doc_x,
                session.doc_y,
                data,
            ))
        });
        let mut text_draft = if new_text_draft.is_some() {
            None
        } else {
            self.state.read(cx).text_edit.as_ref().map(|session| {
                let mut data = session.data.clone();
                data.content = session.content.clone();
                (session.layer_id.clone(), data)
            })
        };
        if new_text_draft.is_none()
            && text_draft.is_none()
            && let Some(ColorPickerLayerPreview::Text {
                layer_id, draft, ..
            }) = self.color_picker_layer_preview.as_ref()
        {
            text_draft = Some((layer_id.clone(), draft.clone()));
        }
        let shape_draft = match self.color_picker_layer_preview.as_ref() {
            Some(ColorPickerLayerPreview::Shape {
                layer_id, draft, ..
            }) => Some((layer_id.clone(), draft.clone())),
            _ => None,
        };
        if new_text_draft.is_none()
            && text_draft.is_none()
            && let Some((layer_id, data, _)) = self.text_stroke_drag.as_ref()
        {
            text_draft = Some((layer_id.clone(), data.clone()));
        }
        if new_text_draft.is_none() && text_draft.is_none() && font_preview.is_some() {
            text_draft = self.selected_text_target(cx);
        }
        if let (Some(family), Some((_, data))) = (font_preview, text_draft.as_mut()) {
            data.font_family = family;
        }
        let frame = {
            let loaded = self.sessions.get(&doc_id)?.loaded_document();
            let content = loaded.content_snapshot();
            if let Some((layer_id, insert_index, doc_x, doc_y, data)) = new_text_draft.as_ref() {
                self.gpu_viewport.frame_with_new_text_draft(
                    &content,
                    &loaded.document,
                    crate::display::gpu_viewport::NewTextDraft {
                        layer_id,
                        insert_index: *insert_index,
                        doc_x: *doc_x,
                        doc_y: *doc_y,
                        data,
                    },
                )
            } else if let Some((layer_id, draft)) = text_draft.as_ref() {
                self.gpu_viewport
                    .frame_with_text_draft(&content, &loaded.document, layer_id, draft)
            } else if let Some((layer_id, draft)) = shape_draft.as_ref() {
                self.gpu_viewport.frame_with_shape_draft(
                    &content,
                    &loaded.document,
                    layer_id,
                    draft,
                )
            } else {
                self.gpu_viewport.frame(&content, &loaded.document)
            }
        };
        let Some(mut frame) = frame else {
            self.gpu_viewport.refuse();
            if was_healthy && self.recover_cpu_after_gpu_refusal(cx) {
                window.request_animation_frame();
            }
            return None;
        };
        self.preview_stroke_on_gpu_frame(&mut frame);
        let active_layer = frame.index_of(selected.as_deref());
        // A slider drag previews its value here; core stays untouched until
        // the pointer is released.
        if let Some(update) = self.last_slider_preview_update {
            match update {
                slider::PendingSliderUpdate::Adjustment { channel, value } => {
                    if let Some(index) = active_layer {
                        frame.override_adjustment(index, channel, value as f32);
                    }
                }
                slider::PendingSliderUpdate::Opacity { value } => {
                    let ids = self.unlocked_selected_core_ids(
                        cx,
                        &doc_id,
                        selected.as_deref().unwrap_or_default(),
                    );
                    for id in ids {
                        if let Some(index) = frame.index_of(Some(&id)) {
                            frame.override_opacity(index, value as f32);
                        }
                    }
                }
            }
        }
        // Transform drags preview on the canvas only until they commit, so
        // mirror the previewed transforms into this frame.
        if let Some(drag) = &self.transform_drag
            && let Some(index) = frame.index_of(Some(&drag.layer_id))
        {
            frame.override_transform(index, &drag.preview);
        }
        if let Some(drag) = &self.group_transform_drag {
            for (id, preview) in &drag.previews {
                if let Some(index) = frame.index_of(Some(id)) {
                    frame.override_transform(index, preview);
                }
            }
        }
        let crop_preview = self.gpu_crop_preview(cx);
        let viewport = crate::display::gpu_viewport::viewport(
            bounds,
            window.scale_factor(),
            (doc_w, doc_h),
            (page_x, page_y, page_w, page_h),
        );
        let presented =
            self.gpu_viewport
                .present(window, Some(&frame), viewport, active_layer, crop_preview);
        if self.gpu_viewport.uploads_deferred() {
            window.request_animation_frame();
        }
        if presented.is_none() && was_healthy && self.recover_cpu_after_gpu_refusal(cx) {
            window.request_animation_frame();
        }
        if let Some(present) = &presented {
            self.last_gpu_present = Some((doc_id, present.clone()));
        }
        presented
    }

    /// After a GPU refusal, hand the canvas back to the CPU path: reinstall a
    /// transform preview the GPU can no longer show, schedule a stale canvas'
    /// viewport projection, and ask for the frame that paints it.
    fn recover_cpu_after_gpu_refusal(&mut self, cx: &mut Context<Self>) -> bool {
        if let Some(drag) = self.transform_drag.clone() {
            let _ = self.preview_transform_single(&drag.layer_id, &drag.start, &drag.preview, cx);
        }
        if let Some(drag) = self.group_transform_drag.clone() {
            let _ = self.preview_transform_group(&drag.members, &drag.previews, cx);
        }
        self.restore_cpu_slider_preview(cx);
        // The refused GPU frame consumed the stroke's pending tiles; rebuild
        // the CPU preview from every touched tile so no stroke section drops.
        if self.input.has_active_brush() {
            if let Some(stroke) = self.input.active_brush_mut() {
                stroke.buffer.mark_all_pending();
            }
            self.stroke_preview = None;
            if let Err(error) = self.push_brush_preview(cx) {
                eprintln!("photrez: brush preview failed: {error}");
            }
        }
        // The GPU owned the live Crop preview; hand it back before the frame.
        self.maybe_schedule_crop_preview(cx);
        if (self.state.read(cx).text_edit.is_some()
            || self.state.read(cx).font_preview.is_some()
            || self.text_stroke_drag.is_some()
            || self.color_picker_layer_preview.is_some())
            && !self.gpu_viewport.healthy()
        {
            // The draft lives only in UI state; reinstall its CPU patch after fallback.
            cx.spawn(async move |this, cx| {
                let _ = this.update(cx, |app, cx| app.restore_text_cpu_preview(cx));
            })
            .detach();
        }
        if self
            .active_document
            .as_ref()
            .is_some_and(|active| active.canvas_stale)
        {
            self.maybe_schedule_viewport_projection(cx);
            return true;
        }
        false
    }

    /// Drain finished draws and fold them into the dev frame readout.
    #[cfg(feature = "input-measurement")]
    fn poll_frame_metrics(&mut self) {
        for event in self.frame_collector.collect_unseen() {
            if let gpui_kit::profiler::FrameEvent::Draw(timing) = event {
                self.frame_samples.push_back(timing.draw_duration());
                while self.frame_samples.len() > 120 {
                    self.frame_samples.pop_front();
                }
            }
        }
    }

    /// The live p50/p95 over the last 120 draws; empty until the first draw.
    /// Without the measurement feature no profiler events exist, so the
    /// resting metrics are returned and the Frame cell keeps its layout.
    pub fn frame_metrics(&self) -> crate::views::status_bar::FrameMetrics {
        #[cfg(feature = "input-measurement")]
        {
            let samples: Vec<Duration> = self.frame_samples.iter().copied().collect();
            crate::views::status_bar::frame_metrics_from_samples(&samples)
        }
        #[cfg(not(feature = "input-measurement"))]
        {
            crate::views::status_bar::FrameMetrics::default()
        }
    }

    /// Writes the last seen geometry when it differs from the record already on
    /// disk. `settled` marks the end of a gesture (focus loss, quit), where the
    /// throttle must not skip the final position.
    fn persist_bounds(&mut self, settled: bool) {
        let Some(geometry) = self.live else {
            return;
        };
        if self.saved == Some(geometry) {
            return;
        }
        if !settled
            && self
                .saved_at
                .is_some_and(|at| at.elapsed() < WRITE_INTERVAL)
        {
            return;
        }
        if let Some(settings) = &self.settings {
            settings.write(window_state::KEY, &window_state::encode(geometry));
        }
        self.saved = Some(geometry);
        self.saved_at = Some(Instant::now());
    }

    fn open_startup_path(&mut self, path: &Path, cx: &mut Context<Self>) -> Result<(), String> {
        if !path.is_file() || !crate::is_supported_startup_path(path) {
            return Err("startup path must be an existing supported image or .ptz file".to_owned());
        }
        let file_io = self.ensure_file_io()?;
        self.open_startup_item(path, file_io.as_ref(), cx)
    }

    pub(crate) fn open_external_paths(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        for path in paths.into_iter().take(cross_doc::MAX_DOCUMENTS) {
            if let Err(error) = self.open_startup_path(&path, cx) {
                eprintln!("photrez: external document was not opened: {error}");
                self.set_status_error(Some(error), cx);
            }
        }
    }

    fn open_startup_item(
        &mut self,
        path: &Path,
        file_io: &dyn FileIo,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if !crate::is_supported_startup_path(path) {
            return Err("startup path must be a supported image or .ptz file".to_owned());
        }
        if is_ptz_extension(path) {
            return self.open_startup_document(path, file_io, cx);
        }
        file_io
            .approve_path(path)
            .map_err(|error| format!("path approval failed: {error:?}"))?;
        let decoded = services::image_files::decode_import(file_io, path)
            .map_err(|error| format!("Open failed ({}): {error}", error.code()))?;
        self.install_import(decoded, path, cx)
    }

    fn open_startup_document(
        &mut self,
        path: &Path,
        file_io: &dyn FileIo,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let (loaded, canvas) = Self::prepare_startup_document(path, file_io)?;
        self.install_document(loaded, canvas, Some(path.to_path_buf()), cx)
    }

    /// Put a prepared document on screen, replacing the current one only when
    /// it has no unsaved changes. A replacement's textures are retired and
    /// released by the next frame.
    fn install_document(
        &mut self,
        mut loaded: LoadedDocument,
        canvas: CanvasImage,
        source_path: Option<PathBuf>,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        loaded.document.set_max_depth(self.history_states);
        self.cancel_canvas_gesture(cx);
        if self.state.read(cx).text_edit.is_some() {
            let _ = self.commit_text_edit(cx);
        }
        let doc_id = loaded.document_id().to_owned();
        let display_name = loaded.content_snapshot().name.to_owned();
        let display_name_for_tab = display_name.clone();
        let active_id = self.active_document.as_ref().map(|doc| doc.doc_id.clone());
        let recent_path = source_path.clone();

        // Any install starts a fresh document instance: drop background results
        // captured from the old one and clear their busy label.
        self.heavy_op_generation = self.heavy_op_generation.wrapping_add(1);
        self.heavy_ops_active.clear();
        self.paint_job_generations
            .retain(|(job_doc_id, _), _| job_doc_id != &doc_id);
        self.stroke_preview = None;
        self.state.update(cx, |state, cx| {
            state.heavy_op = None;
            cx.notify();
        });
        if active_id.as_deref() == Some(doc_id.as_str()) {
            self.cancel_color_picker_for_document_change(cx);
            self.sessions
                .replace(loaded, display_name, source_path)
                .map_err(|error| format!("session replacement failed: {error:?}"))?;
            self.invalidate_projection_for_document_replacement(&doc_id);
        } else {
            let is_new_tab = !self.document_tabs.iter().any(|tab| tab == &doc_id);
            if is_new_tab && self.document_tabs.len() >= cross_doc::MAX_DOCUMENTS {
                return Err(format!(
                    "Workspace full: close a document first (max {})",
                    cross_doc::MAX_DOCUMENTS
                ));
            }
            self.sessions
                .open(loaded, display_name, source_path)
                .map_err(|error| format!("session registration failed: {error:?}"))?;
            self.cancel_color_picker_for_document_change(cx);
            if let Some(previous) = active_id.as_deref() {
                let camera = self
                    .active_document
                    .as_ref()
                    .and_then(|document| document.camera);
                self.tab_cameras.insert(previous.to_string(), camera);
            }
            if is_new_tab {
                self.document_tabs.push(doc_id.clone());
            }
        }
        // Registration succeeded: a rejected reopen keeps the active zoom.
        self.cancel_zoom_animation();
        // A loaded document can reuse serialized ids and epochs.
        self.viewport_cache.evict_document(&doc_id);
        self.gpu_viewport.evict_document(&doc_id);
        self.evict_layer_thumb_cache(&doc_id);
        // A replacement can keep the id but change the pixels: drop the preview.
        self.clear_navigator_preview();

        let camera = if active_id.as_deref() == Some(doc_id.as_str()) {
            self.active_document
                .as_ref()
                .and_then(|document| document.camera)
        } else {
            self.tab_cameras.remove(&doc_id).flatten()
        };
        let retired = self.active_document.replace(ActiveDocument {
            doc_id: doc_id.clone(),
            canvas,
            canvas_stale: false,
            camera,
        });
        if let Some(retired) = retired {
            self.retired_textures.extend(retired.canvas.into_textures());
        }
        self.state.update(cx, |state, _| {
            state.status_error = None;
            state.document_name = display_name_for_tab.clone();
            state.document_id = Some(doc_id.clone());
            state.has_document = true;
        });
        self.reset_transient_for_active_document(cx);
        self.pending_canvas_focus = true;
        // The default Text size follows the new page height until overridden.
        self.refresh_smart_text_size(cx);
        // A write prepared from the previous document's state must not be
        // applied after a replacement, even if its serialized id is reused.
        #[cfg(feature = "agent-bridge")]
        if let Some(bridge) = self.bridge.as_mut() {
            bridge.state_doc_id = None;
            bridge.state_generation = bridge.state_generation.wrapping_add(1);
            bridge.document_instance_generation =
                bridge.document_instance_generation.wrapping_add(1);
        }
        // The captured accessibility tree belongs to the previous document
        // instance. A replacement can keep the same serialized id while showing
        // different controls, so drop the tree until a frame for this instance
        // lands; until then the bridge reports ui_unavailable.
        #[cfg(feature = "agent-bridge")]
        {
            self.a11y_snapshot = None;
            self.a11y_tree_owner = None;
        }
        if let Some(path) = recent_path.as_deref() {
            self.record_recent_file(path, cx);
        }
        self.project_layers(cx);
        self.enforce_memory_policy();
        self.project_history(cx);
        self.project_tabs(cx);
        cx.notify();
        Ok(())
    }

    /// The file boundary is created on first use, so an App launched without a
    /// project can still import and save.
    fn ensure_file_io(&mut self) -> Result<Arc<dyn FileIo>, String> {
        if let Some(file_io) = &self.file_io {
            return Ok(Arc::clone(file_io));
        }
        let settings = self
            .settings
            .as_ref()
            .ok_or_else(|| "settings path is unavailable for path approval".to_owned())?;
        let cache_root = services::settings::user_cache_root()
            .ok_or_else(|| "user cache directory is unavailable".to_owned())?;
        let file_io: Arc<dyn FileIo> = Arc::new(
            LocalFileIo::new(cache_root, settings.trusted_paths_path())
                .map_err(|error| format!("cannot open path approvals: {error:?}"))?,
        );
        self.file_io = Some(Arc::clone(&file_io));
        Ok(file_io)
    }

    fn prepare_startup_document(
        path: &Path,
        file_io: &dyn FileIo,
    ) -> Result<(LoadedDocument, CanvasImage), String> {
        if !is_existing_ptz_file(path) {
            return Err("startup path must be an existing regular .ptz file".to_owned());
        }
        file_io
            .approve_path(path)
            .map_err(|error| format!("path approval failed: {error:?}"))?;
        let mut loaded = services::document::load_document_candidate(file_io, path)
            .map_err(|error| format!("document load failed: {error:?}"))?;
        open::prewarm_display_mips(&loaded);
        let rgba = std::mem::take(&mut loaded.display_rgba);
        let canvas = CanvasImage::from_rgba(loaded.display_width, loaded.display_height, rgba)
            .map_err(|error| format!("document presentation failed: {error:?}"))?;
        Ok((loaded, canvas))
    }
}

fn is_ptz_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("ptz"))
}

fn is_existing_ptz_file(path: &Path) -> bool {
    is_ptz_extension(path) && std::fs::metadata(path).is_ok_and(|metadata| metadata.is_file())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SaveTargetFormat {
    Ptz,
    Flat(crate::state::ExportFormat),
}

pub(crate) fn resolve_save_path(path: &Path) -> Result<(PathBuf, SaveTargetFormat), String> {
    match path.extension().and_then(OsStr::to_str) {
        None => Ok((path.with_extension("ptz"), SaveTargetFormat::Ptz)),
        Some(ext) if ext.eq_ignore_ascii_case("ptz") => {
            Ok((path.to_path_buf(), SaveTargetFormat::Ptz))
        }
        Some(ext) if ext.eq_ignore_ascii_case("png") => Ok((
            path.to_path_buf(),
            SaveTargetFormat::Flat(crate::state::ExportFormat::Png),
        )),
        Some(ext) if ext.eq_ignore_ascii_case("jpg") || ext.eq_ignore_ascii_case("jpeg") => Ok((
            path.to_path_buf(),
            SaveTargetFormat::Flat(crate::state::ExportFormat::Jpeg),
        )),
        Some(ext) if ext.eq_ignore_ascii_case("webp") => Ok((
            path.to_path_buf(),
            SaveTargetFormat::Flat(crate::state::ExportFormat::WebP),
        )),
        Some(other) => Err(format!(
            "Save As failed: unsupported format .{other} (use .ptz, .png, .jpg, or .webp)"
        )),
    }
}

pub(crate) fn save_format_for_source(path: &Path) -> Option<SaveTargetFormat> {
    resolve_save_path(path).ok().map(|(_, format)| format)
}

/// Pair a captured accessibility tree with the document instance that rendered it.
/// GPUI returns the last completed frame's tree, so a document switch or
/// replacement leaves the old tree in the buffer. An unknown or mismatched
/// owner publishes no tree; the bridge stays unavailable until a frame for the
/// current instance lands.
/// (document id, instance generation, selection key) that painted a tree.
#[cfg(feature = "agent-bridge")]
type A11yOwner = (String, u64, (u64, Option<String>));

#[cfg(feature = "agent-bridge")]
fn a11y_frame_snapshot(
    current_doc: Option<A11yOwner>,
    tree_owner: Option<Option<A11yOwner>>,
    tree: Option<String>,
) -> Option<(Option<A11yOwner>, String)> {
    if tree_owner != Some(current_doc.clone()) {
        return Some((current_doc, String::new()));
    }
    tree.map(|tree| (current_doc, tree))
}

#[cfg(feature = "agent-bridge")]
fn a11y_snapshot_needs_frame(tree: Option<&str>) -> bool {
    tree.is_none_or(str::is_empty)
}

/// The window's restorable geometry: a normal window's bounds, or a maximized
/// window's restore bounds plus its state. `WindowBounds::Maximized` carries
/// the restore rect by contract, so a maximized window is never remembered as
/// a normal window the size of the screen.
///
/// The shell exposes no fullscreen command; a fullscreen window's restore rect
/// is the honest record of where it was before.
fn restorable_geometry(window: &Window) -> WindowGeometry {
    match window.window_bounds() {
        WindowBounds::Windowed(bounds) => WindowGeometry::of(bounds, false),
        WindowBounds::Maximized(bounds) => WindowGeometry::of(bounds, true),
        WindowBounds::Fullscreen(bounds) => WindowGeometry::of(bounds, false),
    }
}

impl Render for App {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if std::mem::take(&mut self.pending_window_close) {
            window.remove_window();
        }
        self.window_scale = window.scale_factor();
        crate::app::cursor::set_canvas_rect(
            self.canvas_bounds.get().map(|bounds| {
                (
                    f32::from(bounds.origin.x),
                    f32::from(bounds.origin.y),
                    f32::from(bounds.size.width),
                    f32::from(bounds.size.height),
                )
            }),
            self.canvas_capture.get().is_some(),
            self.window_scale,
        );
        let gpu_healthy = self.gpu_viewport.healthy();
        self.state
            .update(cx, |state, _| state.gpu_viewport_active = gpu_healthy);
        #[cfg(feature = "agent-bridge")]
        {
            self.a11y_active = window.is_a11y_active();
        }
        // Only the live bridge reads the captured tree. Drop the cached tree
        // when no bridge exists so a stale one is never served after revoke.
        #[cfg(feature = "agent-bridge")]
        if self.bridge.is_some() {
            let instance_generation = self
                .bridge
                .as_ref()
                .map_or(0, |bridge| bridge.document_instance_generation);
            let selection_key = {
                let state = self.state.read(cx);
                (state.selected_layer, state.paint_target_core_id.clone())
            };
            let current_doc = self.active_document.as_ref().map(|doc| {
                (
                    doc.doc_id.clone(),
                    instance_generation,
                    selection_key.clone(),
                )
            });
            let tree_owner = self.a11y_tree_owner.clone();
            let tree = window.debug_a11y_tree_json();
            // An inactive frame captures no tree. Do not record it as owned by
            // the current document, or a later frame would serve it as that
            // document's tree.
            self.a11y_tree_owner = self.a11y_active.then(|| current_doc.clone());
            self.a11y_snapshot = a11y_frame_snapshot(current_doc, tree_owner, tree);
            if self.a11y_active
                && a11y_snapshot_needs_frame(
                    self.a11y_snapshot.as_ref().map(|(_, tree)| tree.as_str()),
                )
            {
                window.request_animation_frame();
            }
        } else {
            self.a11y_snapshot = None;
            self.a11y_tree_owner = None;
        }
        self.maybe_schedule_viewport_projection(cx);
        if self.step_zoom_animation(cx) {
            window.request_animation_frame();
        }
        self.maybe_schedule_crop_preview(cx);
        #[cfg(feature = "agent-bridge")]
        self.maybe_schedule_consent_redraw(cx);
        if self.state.read(cx).overlay_owns_canvas() {
            crate::app::cursor::set_rotate(false, 0);
            crate::app::cursor::set_brush_hidden(false);
            crate::app::cursor::set_tool_cursor(None);
            self.release_photrez_system_pointer();
            if cfg!(any(target_os = "linux", target_os = "freebsd")) {
                cx.set_pointer_hidden(false);
            }
            crate::app::ring_overlay::hide();
            self.native_ring_active = false;
        }
        // A dialog that has just closed gives focus back to whatever held it
        // before. The saved handle is refreshed only while no dialog is up, so
        // on the frame a dialog disappears it still names the pre-dialog element.
        let dialog_id = self.state.read(cx).active_dialog;
        let dialog_open = dialog_id.is_some();
        if dialog_open
            || self.state.read(cx).loading.is_some()
            || self.state.read(cx).color_picker.is_none()
        {
            self.release_color_picker_pointer(window);
        }
        if self.dialog_was.is_some()
            && !dialog_open
            && let Some(handle) = self.shell_focus_before_dialog.take()
        {
            handle.focus(window, cx);
        }
        // An open-to-open replacement also needs another frame: the tree from
        // this frame still shows the previous dialog.
        let dialog_changed = dialog_id != self.dialog_was;
        self.dialog_was = dialog_id;
        if dialog_changed && dialog_id == Some(DialogId::Settings) {
            self.refresh_performance_snapshot(cx);
        }
        // A dialog opened by a global action focuses its chrome here for Escape.
        let chrome_focus = match dialog_id {
            Some(
                DialogId::Export
                | DialogId::Print
                | DialogId::Recovery
                | DialogId::PaintAdjustmentPrompt
                | DialogId::RasterizeLayerPrompt,
            ) => true,
            #[cfg(feature = "agent-bridge")]
            Some(DialogId::AgentConsent) => true,
            _ => false,
        };
        if dialog_changed && chrome_focus {
            window.focus(&self.dialog_focus, cx);
        }
        // The tree captured at the top of this frame still shows the dialog
        // that is closing, or predates one that is opening. Request one more
        // frame so the cache reflects what this frame paints.
        if dialog_changed {
            window.request_animation_frame();
        }
        if !dialog_open {
            self.shell_focus_before_dialog = window.focused(cx);
        }
        if !dialog_open
            && self.state.read(cx).loading.is_none()
            && self.state.read(cx).color_picker.is_none()
            && (self.picker_focus.is_focused(window)
                || (std::mem::take(&mut self.pending_canvas_focus)
                    && !self.shortcut_input_blocked(cx)))
        {
            window.focus(&self.canvas_focus_handle, cx);
        }
        #[cfg(feature = "input-measurement")]
        let render_identity = self.active_document.as_ref().and_then(|document| {
            let version = self
                .sessions
                .get(&document.doc_id)?
                .loaded_document()
                .document
                .history_version();
            Some((document.doc_id.clone(), version))
        });
        #[cfg(feature = "input-measurement")]
        if let Some(marker) = self.measurement.rendered(
            Instant::now(),
            render_identity
                .as_ref()
                .map(|(doc_id, version)| (doc_id.as_str(), *version)),
        ) {
            cx.emit(marker);
        }
        // The geometry is sampled here because this is the only place the root
        // is handed a live window every frame.
        self.remember_bounds(window);
        #[cfg(feature = "input-measurement")]
        self.poll_frame_metrics();
        let frame = self.frame_metrics();
        if std::mem::take(&mut self.pending_new_document_focus) {
            window.focus(&self.new_document_focus, cx);
        }
        for texture in self.retired_textures.drain(..) {
            let _ = window.drop_image(texture);
        }
        // Delegate to the workspace renderer.
        let cursor = self.canvas_cursor_policy(cx);
        let camera = self.active_camera();
        // A size, zoom or layer change moves no pointer but still reshapes the
        // ring; refresh the native bitmap before deciding the painted path.
        #[cfg(not(test))]
        if !window.is_window_active() {
            self.hover_pos = None;
            crate::app::ring_overlay::hide();
            crate::app::cursor::reset();
            self.native_ring_active = false;
        }
        let ring = self.brush_ring_for_overlay(cx);
        let native = window.is_window_active()
            && ring.is_some_and(|ring| crate::app::ring_overlay::show(ring, self.window_scale));
        if !native {
            crate::app::ring_overlay::hide();
        }
        self.native_ring_active = native;
        if window.is_window_active() && !self.state.read(cx).overlay_owns_canvas() {
            crate::app::cursor::reapply_active();
        }
        self.refresh_shape_preview(cx);
        let overlay = self.canvas_overlay(cx);
        // Compose the GPU viewport before the canvas borrow below; a refusal
        // leaves the CPU paint list in charge.
        let gpu_present = self.gpu_viewport_present(window, cx);
        let has_pixel_selection = self.pixel_selection_present();
        let has_copyable_selection = self.copy_cut_enabled(cx);
        let has_selection_clipboard = self.selection_clipboard_present();
        let can_undo = self.can_undo_document(cx);
        let can_redo = self.can_redo_document(cx);
        let committed_selection = self.committed_selection();
        let transform_readout = self.transform_readout(cx);
        let text_transform = self
            .selected_layer_for_cursor(cx)
            .ok()
            .filter(|(_, layer)| {
                matches!(
                    layer.layer_type,
                    photrez_core::document::content::LayerType::Text
                )
            })
            .map(|(_, layer)| layer.transform);
        // One consent observation feeds both bars: sampling granted and
        // expired separately could mount Revoke and Renew together if the
        // deadline passes between the two calls.
        #[cfg(feature = "agent-bridge")]
        let (consent_granted, consent_expired) = {
            let consent = self.bridge_consent();
            let granted = consent != crate::agent_bridge::BridgeConsent::None;
            (granted, !granted && self.bridge_consent_expired())
        };
        #[cfg(not(feature = "agent-bridge"))]
        let (consent_granted, consent_expired) = (false, false);
        let canvas = self
            .active_document
            .as_ref()
            .map(|document| &document.canvas);
        let navigator_preview = self.active_document.as_ref().and_then(|active| {
            // A current CPU base is fresher; the preview stands in only while stale.
            if !active.canvas_stale {
                return None;
            }
            self.navigator_preview
                .as_ref()
                .filter(|preview| preview.doc_id == active.doc_id)
        });
        workspace::render(
            &self.state,
            window,
            canvas,
            navigator_preview,
            gpu_present,
            camera,
            overlay,
            text_transform,
            Rc::clone(&self.canvas_bounds),
            Rc::clone(&self.checker_cache),
            Rc::clone(&self.navigator_bounds),
            &self.layer_thumbs,
            &self.canvas_focus_handle,
            &self.layers_tab_focus,
            &self.history_tab_focus,
            &self.resize_focus,
            &self.new_document_focus,
            &self.dialog_focus,
            &self.picker_focus,
            Rc::clone(&self.canvas_capture),
            Rc::clone(&self.color_picker_capture),
            cursor,
            has_pixel_selection,
            has_copyable_selection,
            has_selection_clipboard,
            can_undo,
            can_redo,
            committed_selection,
            transform_readout,
            frame,
            self.status_tip(cx),
            consent_granted,
            consent_expired,
            cx,
        )
    }
}

#[cfg(test)]
mod tests;

#[cfg(all(test, feature = "agent-bridge"))]
mod a11y_capture_tests {
    use super::{a11y_frame_snapshot, a11y_snapshot_needs_frame};

    /// A tree is published only with the frame identity that built it: a
    /// document switch publishes no tree until a frame painted with the new
    /// document lands.
    #[test]
    fn a11y_tree_is_labeled_with_the_frame_that_built_it() {
        let old = Some(("doc-a".to_owned(), 0, (1, None)));
        let current = Some(("doc-b".to_owned(), 0, (1, None)));
        assert_eq!(
            a11y_frame_snapshot(current.clone(), Some(old), Some("tree-a".to_owned())),
            Some((current.clone(), String::new()))
        );
        assert_eq!(
            a11y_frame_snapshot(
                current.clone(),
                Some(current.clone()),
                Some("tree-b".to_owned())
            ),
            Some((current.clone(), "tree-b".to_owned()))
        );
        // A selection change is part of the frame identity: it publishes no
        // tree until a frame painted with it lands.
        let reselected = Some(("doc-b".to_owned(), 0, (2, None)));
        assert_eq!(
            a11y_frame_snapshot(reselected.clone(), Some(current), Some("tree-b".to_owned())),
            Some((reselected, String::new()))
        );
    }

    /// A same-id replacement is a new instance: the generation distinguishes
    /// them, and the switch frame publishes no controls until a tree for the
    /// new instance lands.
    #[test]
    fn a11y_tree_is_dropped_when_the_document_instance_is_replaced() {
        assert_eq!(
            a11y_frame_snapshot(
                Some(("doc-a".to_owned(), 2, (1, None))),
                Some(Some(("doc-a".to_owned(), 1, (1, None)))),
                Some("stale-tree".to_owned())
            ),
            Some((Some(("doc-a".to_owned(), 2, (1, None))), String::new())),
            "a replacement instance publishes no controls until a fresh tree lands"
        );
        let install = include_str!("app.rs")
            .split("fn install_document(")
            .nth(1)
            .expect("install_document body")
            .split("\n    fn ")
            .next()
            .expect("install_document only");
        assert!(
            install.contains("self.a11y_snapshot = None"),
            "install_document must drop the tree on same-id replacement"
        );
        assert!(
            install.contains("bridge.document_instance_generation"),
            "install_document must advance the document instance generation"
        );
    }

    /// Closing the last document publishes an empty transition frame, then
    /// captures the next empty-workspace tree.
    #[test]
    fn a11y_tree_is_cleared_when_the_last_document_closes() {
        let previous_doc = Some(("doc-a".to_owned(), 0, (1, None)));
        assert_eq!(
            a11y_frame_snapshot(
                None,
                Some(previous_doc),
                Some("old-document-tree".to_owned())
            ),
            Some((None, String::new()))
        );
        assert_eq!(
            a11y_frame_snapshot(None, Some(None), Some("empty-workspace-tree".to_owned())),
            Some((None, "empty-workspace-tree".to_owned()))
        );
    }

    /// Unknown and stale tree owners publish no controls; only a tree from a
    /// frame rendered for the active instance is published.
    #[test]
    fn a11y_tree_waits_for_a_tree_from_the_active_instance() {
        let current = Some(("doc-a".to_owned(), 3, (1, None)));
        let stale = Some(("doc-a".to_owned(), 2, (1, None)));
        for owner in [None, Some(stale)] {
            assert_eq!(
                a11y_frame_snapshot(current.clone(), owner, Some("old-tree".to_owned())),
                Some((current.clone(), String::new())),
                "a tree from an unknown or previous instance must not be published"
            );
        }
        assert_eq!(
            a11y_frame_snapshot(current.clone(), Some(current.clone()), None),
            None,
            "no tree yet means ui_unavailable, not an empty published tree"
        );
        assert_eq!(
            a11y_frame_snapshot(
                current.clone(),
                Some(current.clone()),
                Some("fresh-tree".to_owned())
            ),
            Some((current, "fresh-tree".to_owned()))
        );
    }

    /// A missing capture and a transition marker request another draw; a
    /// captured tree stops the requests.
    #[test]
    fn a11y_capture_requests_frames_until_a_tree_is_cached() {
        assert!(a11y_snapshot_needs_frame(None));
        assert!(a11y_snapshot_needs_frame(Some("")));
        assert!(!a11y_snapshot_needs_frame(Some("{\"nodes\":{}}")));
        let render = include_str!("app.rs")
            .split("fn render(")
            .nth(1)
            .expect("render body")
            .split("self.maybe_schedule_viewport_projection")
            .next()
            .expect("render head");
        assert!(render.contains("window.request_animation_frame()"));
        // An open or close repaints after this frame's capture, so the cached
        // tree must be refreshed once more. The identity is compared, not just
        // presence, because Print can replace Export while a dialog is open.
        let dialog = include_str!("app.rs")
            .split("let dialog_id = self.state.read(cx).active_dialog;")
            .nth(1)
            .expect("dialog block")
            .split("if !dialog_open")
            .next()
            .expect("dialog state update");
        assert!(dialog.contains("let dialog_changed = dialog_id != self.dialog_was;"));
        assert!(dialog.contains("if dialog_changed {"));
        assert!(dialog.contains("window.request_animation_frame();"));
    }

    /// Capture is gated on a live bridge, and the cached tree is cleared when
    /// the bridge stops.
    #[test]
    fn a11y_snapshot_is_captured_only_for_a_live_bridge() {
        let source = include_str!("app.rs");
        let render = source.split("fn render(").nth(1).expect("render body");
        let head = render
            .split("self.maybe_schedule_viewport_projection")
            .next()
            .expect("render head");
        assert!(head.contains("self.a11y_active = window.is_a11y_active()"));
        assert!(head.contains("if self.bridge.is_some()"));
        assert!(head.contains(".debug_a11y_tree_json()"));
        assert!(head.contains("a11y_frame_snapshot("));
        assert!(
            head.contains("self.a11y_tree_owner = self.a11y_active.then(|| current_doc.clone())")
        );
        assert!(
            !head.contains("self.a11y_snapshot.as_ref().map(|(doc, _)| doc.clone())"),
            "the producing identity must not be inferred from the published snapshot"
        );
        assert!(head.contains("self.a11y_snapshot = None"));
    }
}
