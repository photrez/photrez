//! Building the app: the constructors and the long `new_inner` that wires state,
//! actions, focus and the startup document together.

use super::*;

/// Binds a primary-modifier chord; macOS also keeps the legacy Ctrl chord.
fn primary_bindings<A: gpui_kit::Action>(
    cx: &gpui_kit::App,
    chord: &str,
    action: A,
    context: Option<&str>,
) -> Vec<KeyBinding> {
    let mut bindings = Vec::new();
    if cx.platform_info().is_mac()
        && let Some(rest) = chord.strip_prefix("secondary-")
    {
        bindings.push(key_binding(
            cx,
            &format!("ctrl-{rest}"),
            action.boxed_clone(),
            context,
        ));
    }
    bindings.push(key_binding(cx, chord, Box::new(action), context));
    bindings
}

#[allow(clippy::expect_used)] // chords and contexts are compile-time literals
fn key_binding(
    cx: &gpui_kit::App,
    chord: &str,
    action: Box<dyn gpui_kit::Action>,
    context: Option<&str>,
) -> KeyBinding {
    let context = context.map(|context| {
        let predicate =
            gpui_kit::KeyBindingContextPredicate::parse(context).expect("binding context is valid");
        std::rc::Rc::new(predicate)
    });
    KeyBinding::load(chord, action, context, false, None, cx).expect("binding chord is valid")
}

impl App {
    /// The cache a launch may recover from: only a settings-backed one owns the
    /// real user cache directory.
    pub(super) fn startup_cache_root(settings: &Option<FileSettings>) -> Option<PathBuf> {
        settings
            .as_ref()
            .and_then(|_| services::settings::user_cache_root())
    }

    /// Creates a new `App`, wiring state, actions, focus and the startup
    /// document, and subscribing to the window geometry it will persist.
    pub fn new(
        window: &mut Window,
        settings: Option<FileSettings>,
        open_path: Option<PathBuf>,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::new_with_paths(window, settings, open_path.into_iter().collect(), cx)
    }

    pub fn new_with_paths(
        window: &mut Window,
        settings: Option<FileSettings>,
        open_paths: Vec<PathBuf>,
        cx: &mut Context<Self>,
    ) -> Self {
        let cache_root = Self::startup_cache_root(&settings);
        Self::new_inner(window, settings, open_paths, None, cache_root, cx)
    }

    #[cfg(test)]
    pub(crate) fn new_with_paths_and_file_io(
        window: &mut Window,
        settings: Option<FileSettings>,
        open_paths: Vec<PathBuf>,
        file_io: Arc<dyn FileIo>,
        cx: &mut Context<Self>,
    ) -> Self {
        let cache_root = Self::startup_cache_root(&settings);
        Self::new_inner(window, settings, open_paths, Some(file_io), cache_root, cx)
    }

    /// A launch with no user cache: the caller supplies its own file boundary,
    /// so startup recovery and autosave never read or write the real app
    /// cache. The measurement harness uses this.
    #[cfg(feature = "input-measurement")]
    pub(crate) fn new_sandboxed(
        window: &mut Window,
        settings: Option<FileSettings>,
        open_path: Option<PathBuf>,
        file_io: Arc<dyn FileIo>,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::new_inner(
            window,
            settings,
            open_path.into_iter().collect(),
            Some(file_io),
            None,
            cx,
        )
    }

    #[cfg(test)]
    pub(crate) fn new_with_file_io(
        window: &mut Window,
        settings: Option<FileSettings>,
        open_path: Option<PathBuf>,
        file_io: Arc<dyn FileIo>,
        cx: &mut Context<Self>,
    ) -> Self {
        let cache_root = Self::startup_cache_root(&settings);
        Self::new_inner(
            window,
            settings,
            open_path.into_iter().collect(),
            Some(file_io),
            cache_root,
            cx,
        )
    }

    /// A mount whose startup recovery reads a cache the test owns. Without this
    /// seam the explicit-open-then-recovery order only runs when the process has
    /// a real user cache directory, so no mounted test could drive it.
    #[cfg(test)]
    pub(crate) fn new_with_cache_root(
        window: &mut Window,
        settings: Option<FileSettings>,
        open_path: Option<PathBuf>,
        file_io: Arc<dyn FileIo>,
        cache_root: PathBuf,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::new_inner(
            window,
            settings,
            open_path.into_iter().collect(),
            Some(file_io),
            Some(cache_root),
            cx,
        )
    }

    pub(super) fn new_inner(
        window: &mut Window,
        settings: Option<FileSettings>,
        open_paths: Vec<PathBuf>,
        file_io: Option<Arc<dyn FileIo>>,
        cache_root: Option<PathBuf>,
        cx: &mut Context<Self>,
    ) -> Self {
        let state = AppState::empty();
        #[cfg(not(test))]
        let gpu_sentinel = services::gpu_sentinel::GpuSentinel::new(cache_root.clone());
        #[cfg(test)]
        let gpu_sentinel = services::gpu_sentinel::GpuSentinel::disabled();
        let gpu_mode = services::gpu_sentinel::resolve_startup_gpu_mode(
            std::env::var(photrez_gpu::VIEWPORT_FLAG).ok().as_deref(),
            settings
                .as_ref()
                .and_then(|store| store.read(photrez_gpu::SETTINGS_KEY))
                .as_deref(),
            photrez_gpu::PLATFORM_HAS_GPU_BACKEND,
            &gpu_sentinel,
        );
        let memory_limit_mb = settings
            .as_ref()
            .and_then(|store| store.read(services::memory::LIMIT_KEY))
            .and_then(|value| services::memory::parse_mib(&value))
            .and_then(|mib| u32::try_from(mib).ok());
        let memory_limit_bytes = services::memory::limit_bytes(
            settings
                .as_ref()
                .and_then(|store| store.read(services::memory::LIMIT_KEY))
                .as_deref(),
        );
        let history_states = services::memory::history_states(
            settings
                .as_ref()
                .and_then(|store| store.read(services::memory::HISTORY_KEY))
                .as_deref(),
        );
        let autosave_interval_secs = services::autosave::autosave_interval_secs(
            settings
                .as_ref()
                .and_then(|store| store.read(services::autosave::INTERVAL_KEY))
                .as_deref(),
        );
        let auto_copy_hex = settings
            .as_ref()
            .is_some_and(|settings| services::clipboard::auto_copy_hex_enabled(settings));

        let mut bindings = Vec::new();
        bindings.extend(primary_bindings(cx, "secondary-n", NewDocumentAction, None));
        bindings.extend(primary_bindings(
            cx,
            "secondary-shift-p",
            ToggleSidePanelsAction,
            None,
        ));
        bindings.extend(primary_bindings(
            cx,
            "secondary-shift-t",
            canvas_input::ToggleChromeAction,
            None,
        ));
        bindings.extend(primary_bindings(cx, "secondary-s", SaveDocument, None));
        bindings.extend(primary_bindings(
            cx,
            "secondary-shift-s",
            SaveDocumentAs,
            None,
        ));
        bindings.extend(primary_bindings(cx, "secondary-o", OpenDocument, None));
        bindings.extend(primary_bindings(
            cx,
            "secondary-alt-e",
            ExportDocument,
            None,
        ));
        bindings.extend(primary_bindings(cx, "secondary-p", PrintDocument, None));
        bindings.extend(primary_bindings(cx, "secondary-w", CloseDocument, None));
        bindings.extend([
            KeyBinding::new(
                "v",
                canvas_input::SetCanvasTool(ToolId::Move),
                Some("!NumField"),
            ),
            KeyBinding::new(
                "m",
                canvas_input::SetCanvasTool(ToolId::Selection),
                Some("!NumField"),
            ),
            KeyBinding::new(
                "c",
                canvas_input::SetCanvasTool(ToolId::Crop),
                Some("!NumField"),
            ),
            KeyBinding::new(
                "i",
                canvas_input::SetCanvasTool(ToolId::Eyedropper),
                Some("!NumField"),
            ),
            KeyBinding::new(
                "b",
                canvas_input::SetCanvasTool(ToolId::Brush),
                Some("!NumField"),
            ),
            KeyBinding::new(
                "e",
                canvas_input::SetCanvasTool(ToolId::Eraser),
                Some("!NumField"),
            ),
            KeyBinding::new(
                "g",
                canvas_input::SetCanvasTool(ToolId::PaintBucket),
                Some("!NumField"),
            ),
            KeyBinding::new(
                "shift-g",
                canvas_input::SetCanvasTool(ToolId::Gradient),
                Some("!NumField"),
            ),
            KeyBinding::new(
                "u",
                canvas_input::SetCanvasTool(ToolId::Shape),
                Some("!NumField"),
            ),
            KeyBinding::new(
                "t",
                canvas_input::SetCanvasTool(ToolId::Text),
                Some("!NumField"),
            ),
            KeyBinding::new(
                "shift-m",
                canvas_input::ToggleSelectionShape,
                Some("!NumField"),
            ),
            KeyBinding::new(
                "escape",
                canvas_input::CancelCanvasGesture,
                Some("!NumField"),
            ),
            KeyBinding::new(
                "arrowleft",
                layer_tab::LayerDockTabSwitch,
                Some("LayersPanel"),
            ),
            KeyBinding::new(
                "arrowright",
                layer_tab::LayerDockTabSwitch,
                Some("LayersPanel"),
            ),
            KeyBinding::new("up", layer_nav::LayersPanelMoveUp, Some("LayersPanel")),
            KeyBinding::new("down", layer_nav::LayersPanelMoveDown, Some("LayersPanel")),
            KeyBinding::new(
                "shift-up",
                layer_nav::LayersPanelExtendUp,
                Some("LayersPanel"),
            ),
            KeyBinding::new(
                "shift-down",
                layer_nav::LayersPanelExtendDown,
                Some("LayersPanel"),
            ),
            KeyBinding::new(
                "enter",
                layer_nav::LayersPanelToggleVisibility,
                Some("LayersPanel"),
            ),
            KeyBinding::new(
                "space",
                layer_nav::LayersPanelToggleLock,
                Some("LayersPanel"),
            ),
            KeyBinding::new("home", layer_nav::LayersPanelFirst, Some("LayersPanel")),
            KeyBinding::new("end", layer_nav::LayersPanelLast, Some("LayersPanel")),
            KeyBinding::new("ctrl-y", history::RedoDocument, None),
            KeyBinding::new(
                "enter",
                crop::ApplyCropAction,
                Some("!LayersPanel && !NumField"),
            ),
            KeyBinding::new(
                "left",
                crop::NudgeCropLeft,
                Some("!LayersPanel && !Slider && !NumField"),
            ),
            KeyBinding::new(
                "right",
                crop::NudgeCropRight,
                Some("!LayersPanel && !Slider && !NumField"),
            ),
            KeyBinding::new(
                "up",
                crop::NudgeCropUp,
                Some("!LayersPanel && !Slider && !NumField"),
            ),
            KeyBinding::new(
                "down",
                crop::NudgeCropDown,
                Some("!LayersPanel && !Slider && !NumField"),
            ),
            KeyBinding::new(
                "shift-left",
                crop::NudgeCropLeftLarge,
                Some("!LayersPanel && !Slider && !NumField"),
            ),
            KeyBinding::new(
                "shift-right",
                crop::NudgeCropRightLarge,
                Some("!LayersPanel && !Slider && !NumField"),
            ),
            KeyBinding::new(
                "shift-up",
                crop::NudgeCropUpLarge,
                Some("!LayersPanel && !Slider && !NumField"),
            ),
            KeyBinding::new(
                "shift-down",
                crop::NudgeCropDownLarge,
                Some("!LayersPanel && !Slider && !NumField"),
            ),
            KeyBinding::new(
                "delete",
                selection::DeleteSelectionAction,
                Some("!NumField"),
            ),
            KeyBinding::new(
                "backspace",
                selection::DeleteSelectionAction,
                Some("!NumField"),
            ),
            KeyBinding::new("x", color_picker::SwapColorsAction, Some("!NumField")),
            KeyBinding::new("d", color_picker::ResetColorsAction, Some("!NumField")),
            KeyBinding::new("ctrl-tab", documents::NextDocumentTab, None),
            KeyBinding::new("ctrl-shift-tab", documents::PreviousDocumentTab, None),
            KeyBinding::new("tab", color_picker::ColorPickerTabNext, Some("ColorPicker")),
            KeyBinding::new(
                "shift-tab",
                color_picker::ColorPickerTabPrev,
                Some("ColorPicker"),
            ),
            KeyBinding::new("alt-backspace", FillForegroundAction, None),
            KeyBinding::new("alt-delete", FillForegroundAction, None),
            KeyBinding::new("[", canvas_input::DecreaseBrushSize, Some("!NumField")),
            KeyBinding::new("]", canvas_input::IncreaseBrushSize, Some("!NumField")),
            KeyBinding::new(
                "shift-[",
                canvas_input::DecreaseBrushHardness,
                Some("!NumField"),
            ),
            KeyBinding::new(
                "shift-]",
                canvas_input::IncreaseBrushHardness,
                Some("!NumField"),
            ),
            KeyBinding::new("0", layers::SetLayerOpacityDigit(0), Some("!NumField")),
            KeyBinding::new("1", layers::SetLayerOpacityDigit(1), Some("!NumField")),
            KeyBinding::new("2", layers::SetLayerOpacityDigit(2), Some("!NumField")),
            KeyBinding::new("3", layers::SetLayerOpacityDigit(3), Some("!NumField")),
            KeyBinding::new("4", layers::SetLayerOpacityDigit(4), Some("!NumField")),
            KeyBinding::new("5", layers::SetLayerOpacityDigit(5), Some("!NumField")),
            KeyBinding::new("6", layers::SetLayerOpacityDigit(6), Some("!NumField")),
            KeyBinding::new("7", layers::SetLayerOpacityDigit(7), Some("!NumField")),
            KeyBinding::new("8", layers::SetLayerOpacityDigit(8), Some("!NumField")),
            KeyBinding::new("9", layers::SetLayerOpacityDigit(9), Some("!NumField")),
        ]);
        bindings.extend(primary_bindings(
            cx,
            "secondary-a",
            layer_nav::LayersPanelSelectAll,
            Some("LayersPanel"),
        ));
        bindings.extend(primary_bindings(
            cx,
            "secondary-z",
            history::UndoDocument,
            None,
        ));
        bindings.extend(primary_bindings(
            cx,
            "secondary-shift-z",
            history::RedoDocument,
            None,
        ));
        bindings.extend(primary_bindings(
            cx,
            "secondary-0",
            viewport::FitToScreenAction,
            None,
        ));
        bindings.extend(primary_bindings(
            cx,
            "secondary-1",
            viewport::ActualSizeAction,
            None,
        ));
        bindings.extend(primary_bindings(
            cx,
            "secondary-alt-0",
            viewport::ZoomToSelectionAction,
            None,
        ));
        bindings.extend(primary_bindings(
            cx,
            "secondary-=",
            viewport::ZoomInAction,
            None,
        ));
        bindings.extend(primary_bindings(
            cx,
            "secondary-shift-=",
            viewport::ZoomInAction,
            None,
        ));
        bindings.extend(primary_bindings(
            cx,
            "secondary--",
            viewport::ZoomOutAction,
            None,
        ));
        bindings.extend(primary_bindings(
            cx,
            "secondary-shift--",
            viewport::ZoomOutAction,
            None,
        ));
        bindings.extend(primary_bindings(
            cx,
            "secondary-j",
            layers::DuplicateLayerAction,
            None,
        ));
        bindings.extend(primary_bindings(
            cx,
            "secondary-shift-n",
            NewLayerAction,
            None,
        ));
        bindings.extend(primary_bindings(
            cx,
            "secondary-alt-a",
            SelectAllLayersAction,
            None,
        ));
        bindings.extend(primary_bindings(
            cx,
            "secondary-shift-alt-e",
            StampVisibleAction,
            None,
        ));
        bindings.extend(primary_bindings(
            cx,
            "secondary-shift-;",
            tool_settings::ToggleSnapAction,
            None,
        ));
        bindings.extend(primary_bindings(
            cx,
            "secondary-e",
            layers::MergeLayerDownAction,
            None,
        ));
        bindings.extend(primary_bindings(
            cx,
            "secondary-shift-e",
            layers::FlattenDocumentAction,
            None,
        ));
        bindings.extend(primary_bindings(
            cx,
            "secondary-a",
            selection::SelectAllAction,
            Some("!LayersPanel && !NumField"),
        ));
        bindings.extend(primary_bindings(
            cx,
            "secondary-]",
            layers::MoveLayerUpAction,
            None,
        ));
        bindings.extend(primary_bindings(
            cx,
            "secondary-[",
            layers::MoveLayerDownAction,
            None,
        ));
        bindings.extend(primary_bindings(
            cx,
            "secondary-shift-]",
            layers::MoveLayerToTopAction,
            None,
        ));
        bindings.extend(primary_bindings(
            cx,
            "secondary-shift-[",
            layers::MoveLayerToBottomAction,
            None,
        ));
        bindings.extend(primary_bindings(
            cx,
            "secondary-g",
            layers::FlipLayerHorizontalAction,
            None,
        ));
        bindings.extend(primary_bindings(
            cx,
            "secondary-shift-g",
            layers::FlipLayerVerticalAction,
            None,
        ));
        bindings.extend(primary_bindings(
            cx,
            "secondary-d",
            selection::DeselectAction,
            None,
        ));
        bindings.extend(primary_bindings(
            cx,
            "secondary-t",
            selection::ToggleSelectionEditModeAction,
            None,
        ));
        bindings.extend(primary_bindings(
            cx,
            "secondary-i",
            selection::InvertSelectionAction,
            None,
        ));
        bindings.extend(primary_bindings(
            cx,
            "secondary-shift-i",
            selection::InvertSelectionAction,
            None,
        ));
        bindings.extend(primary_bindings(
            cx,
            "secondary-c",
            selection::CopySelectionAction,
            Some("!NumField"),
        ));
        bindings.extend(primary_bindings(
            cx,
            "secondary-x",
            selection::CutSelectionAction,
            Some("!NumField"),
        ));
        bindings.extend(primary_bindings(
            cx,
            "secondary-v",
            selection::PasteSelectionAction,
            Some("!NumField"),
        ));
        bindings.extend(primary_bindings(
            cx,
            "secondary-backspace",
            FillBackgroundAction,
            None,
        ));
        bindings.extend(primary_bindings(
            cx,
            "secondary-delete",
            FillBackgroundAction,
            None,
        ));
        cx.bind_keys(bindings);

        let mut window_watch = Vec::new();
        // Resizes (and any bounds notification) are throttled; the settle
        // points always write.
        window_watch.push(cx.observe_window_bounds(window, |this, window, _cx| {
            this.remember_bounds(window);
            this.persist_bounds(false);
        }));
        // Focus loss is the settle point that follows a move, which the
        // platform reports no event for: sample and write there.
        window_watch.push(cx.observe_window_activation(window, |this, window, cx| {
            if !window.is_window_active() {
                this.handle_window_deactivated(window, cx);
            }
            this.remember_bounds(window);
            this.persist_bounds(true);
        }));
        window_watch.push(cx.on_app_quit(|this, _cx| {
            // Multi-document quit: dirty sessions that are not the one the
            // close prompt handled are written to the recovery store so the
            // next launch can restore them.
            if let Some(root) = this.autosave_cache_root.clone() {
                this.flush_autosaves_for_quit(&root);
            }
            this.persist_bounds(true);
            async {}
        }));
        let close_weak = cx.weak_entity();
        window.on_window_should_close(cx, move |_window, cx| {
            close_weak
                .update(cx, |app, cx| app.should_close_window(cx))
                .unwrap_or(true)
        });

        // Each inline numeric field is a tab stop of its own, so Tab lands on
        // the row the keyboard points at and the keystrokes follow real focus.
        let num_field_foci: Vec<_> = crate::app::num_field::NUM_FIELD_IDS
            .iter()
            .map(|_| cx.focus_handle().tab_stop(true))
            .collect();
        let slider_foci: Vec<_> = (0..crate::state::SliderTarget::COUNT)
            .map(|_| cx.focus_handle().tab_stop(true))
            .collect();
        let move_snap_focus = cx.focus_handle().tab_stop(true);
        let move_auto_select_focus = cx.focus_handle().tab_stop(true);
        let move_transform_focus = cx.focus_handle().tab_stop(true);
        // Dialog text fields are tab stops too, so Tab lands on the field and
        // the keystrokes follow real focus instead of a session index.
        let new_document_field_foci: Vec<_> = (0..crate::state::AppState::NEW_DOCUMENT_FIELD_COUNT)
            .map(|_| cx.focus_handle().tab_stop(true))
            .collect();
        let resize_field_foci: Vec<_> = (0..crate::state::AppState::RESIZE_FIELD_COUNT)
            .map(|_| cx.focus_handle().tab_stop(true))
            .collect();
        let rename_field_focus = cx.focus_handle().tab_stop(true);
        let crop_guide_focus = cx.focus_handle().tab_stop(true);
        let crop_unit_focus = cx.focus_handle().tab_stop(true);
        let crop_classic_focus = cx.focus_handle().tab_stop(true);
        let more_trigger_focus = cx.focus_handle().tab_stop(true);
        let layers_tab_focus = cx.focus_handle().tab_stop(true);
        let history_tab_focus = cx.focus_handle().tab_stop(true);
        let dialog_trap_focus = cx.focus_handle();
        let mut app = Self {
            state: cx.new(|_| {
                let mut state = state;
                state.auto_copy_hex = auto_copy_hex;
                state.focus.num_fields = num_field_foci;
                state.focus.sliders = slider_foci;
                state.focus.move_snap = Some(move_snap_focus);
                state.focus.move_auto_select = Some(move_auto_select_focus);
                state.focus.move_transform = Some(move_transform_focus);
                state.focus.new_document_fields = new_document_field_foci;
                state.focus.resize_fields = resize_field_foci;
                state.focus.rename_field = Some(rename_field_focus);
                state.focus.crop_guide = Some(crop_guide_focus);
                state.focus.crop_unit = Some(crop_unit_focus);
                state.focus.crop_classic = Some(crop_classic_focus);
                state.focus.more_trigger = Some(more_trigger_focus);
                state.focus.dialog_trap = Some(dialog_trap_focus);
                state
            }),
            canvas_focus_handle: cx.focus_handle().tab_stop(true),
            layers_tab_focus,
            history_tab_focus,
            resize_focus: cx.focus_handle(),
            new_document_focus: cx.focus_handle(),
            dialog_focus: cx.focus_handle(),
            shell_focus_before_dialog: None,
            dialog_was: None,
            pending_new_document_focus: false,
            pending_canvas_focus: false,
            text_stroke_drag: None,
            move_nudge_burst: None,
            crop_nudge_burst: None,
            color_picker_layer_preview: None,
            paint_as_is_adjustments: std::collections::HashSet::new(),
            picker_focus: cx.focus_handle(),
            active_document: None,
            gpu_viewport: crate::display::gpu_viewport::GpuViewport::with_sentinel(
                gpu_mode,
                gpu_sentinel,
            ),
            document_tabs: Vec::new(),
            tab_cameras: HashMap::new(),
            layer_thumbs: Vec::new(),
            layer_thumb_cache: HashMap::new(),
            recent_files: Vec::new(),
            dropped_paths: Vec::new(),
            dropped_position: None,
            crop_drag: None,
            move_marquee: None,
            canvas_cross_doc_candidate: None,
            canvas_cross_doc_drag: None,
            transform_drag: None,
            selection_rotation_drag: None,
            selection_resize_drag: None,
            selection_move_drag: None,
            text_edit_drag_anchor: None,
            selection_edit_mode: false,
            group_transform_drag: None,
            zoom_anim: None,
            pending_transform_drag_update: None,
            transform_drag_frame_pending: false,
            transform_drag_frame_generation: 0,
            viewport_cache: viewport_cache::ViewportCache::default(),
            slider_preview_next: None,
            slider_preview_job_active: false,
            slider_preview_job_generation: 0,
            pending_slider_update: None,
            slider_frame_pending: false,
            slider_frame_generation: 0,
            slider_preview: None,
            gpu_slider_preview: false,
            last_slider_preview_update: None,
            #[cfg(feature = "input-measurement")]
            frame_samples: std::collections::VecDeque::new(),
            #[cfg(feature = "input-measurement")]
            frame_collector: gpui_kit::profiler::FrameTimingCollector::new(),
            snap_guides: Vec::new(),
            hover_pos: None,
            window_scale: 1.0,
            native_ring_active: false,
            custom_cursors: crate::app::cursor::CustomCursorRegistry::register_all(cx),
            canvas_hitbox: Rc::new(Cell::new(None)),
            canvas_active_cursor: gpui_kit::ActiveCursor::default(),
            last_cursor: crate::input_policy::CursorPolicy::SystemDefault,
            edge_pointer: None,
            edge_scroll_active: false,
            edge_scroll_generation: 0,
            edge_scroll_task: None,
            live: Some(restorable_geometry(window)),
            saved: None,
            saved_at: None,
            settings,
            gpu_mode,
            memory_limit_bytes,
            memory_limit_mb,
            history_states,
            sessions: SessionRegistry::default(),
            #[cfg(feature = "agent-bridge")]
            a11y_snapshot: None,
            #[cfg(feature = "agent-bridge")]
            a11y_tree_owner: None,
            #[cfg(feature = "agent-bridge")]
            a11y_active: false,
            #[cfg(feature = "agent-bridge")]
            bridge: None,
            #[cfg(feature = "agent-bridge")]
            bridge_task: None,
            #[cfg(feature = "agent-bridge")]
            pending_bridge_consent: false,
            file_io,
            retired_textures: Vec::new(),
            shape_preview_cache: None,
            canvas_refresh_active: false,
            canvas_refresh_generation: 0,
            projection_cache: None,
            projection_key: None,
            projection_generation: 0,
            crop_preview_displayed_key: None,
            crop_preview_running: None,
            crop_preview_failed: None,
            crop_preview_cache_generation: 0,
            #[cfg(test)]
            crop_preview_test_gate: None,
            loading_generation: 0,
            heavy_op_generation: 0,
            paint_job_generations: HashMap::new(),
            heavy_ops_active: Vec::new(),
            document_job: None,
            last_gpu_present: None,
            stroke_preview: None,
            print_backend: Arc::new(PrintService::default()),
            pending_window_close: false,
            pending_close: None,
            input: crate::input_policy::InputState::new(),
            clipboard: None,
            brush_tips: crate::input_policy::BrushTipCache::default(),
            paint_smoother: canvas_input::PaintSmoother::default(),
            brush_axis_lock: None,
            brush_stroke_start: None,
            brush_stroke_start_screen: None,
            brush_anchor: None,
            pending_brush_preview: false,
            brush_preview_frame_pending: false,
            brush_preview_frame_generation: 0,
            brush_target_epoch: None,
            alt_sampling: false,
            picker_canvas_sampling: false,
            brush_adjust: None,
            canvas_capture: Rc::new(Cell::new(None)),
            color_picker_capture: Rc::new(Cell::new(None)),
            canvas_bounds: Rc::new(Cell::new(None)),
            checker_cache: Rc::new(RefCell::new(CheckerCache::default())),
            navigator_bounds: Rc::new(Cell::new(None)),
            navigator_preview: None,
            navigator_preview_key: None,
            navigator_preview_generation: 0,
            navigator_preview_suspended: false,
            space_pressed: false,
            pointer_alt: false,
            pointer_modify: false,
            pan: None,
            slider_dragging: false,
            shape_radius_before_edit: None,
            print_margins_before_edit: None,
            print_scale_before_edit: None,
            slider_drag_opacity: false,
            crop_straighten_document_id: None,
            crop_straighten_history_taken: false,
            #[cfg(feature = "input-measurement")]
            measurement: measurement::InputMeasurement::default(),
            pending_gesture: None,
            panels_at_press: None,
            _window_watch: window_watch,
            #[cfg(test)]
            full_composites: Cell::new(0),
            #[cfg(test)]
            region_refreshes: Cell::new(0),
            #[cfg(test)]
            refresh_after_edits: Cell::new(0),
            #[cfg(test)]
            projection_source_rebuilds: Cell::new(0),
            #[cfg(test)]
            preview_pushes: Cell::new(0),
            autosave_task: None,
            autosave_interval_secs,
            autosave_in_flight: false,
            autosave_superseded: false,
            autosave_cancel: None,
            tab_hover_task: None,
            tab_hover_doc: None,
            autosave_cache_root: None,
        };
        #[cfg(feature = "input-measurement")]
        app.measurement.share_bounds(Rc::clone(&app.canvas_bounds));
        let focus_out = cx.on_focus_out(&app.canvas_focus_handle, window, |this, _, window, cx| {
            let slider_owns_capture = {
                let state = this.state.read(cx);
                [
                    &state.bounds.slider_capture,
                    &state.bounds.brush_menu_capture,
                ]
                .iter()
                .any(|capture| {
                    capture
                        .get()
                        .is_some_and(|held| window.captured_hitbox() == Some(held.hitbox_id))
                })
            };
            this.release_canvas_pointer(window);
            if !slider_owns_capture {
                let crop_gesture = this.state.read(cx).active_tool == ToolId::Crop
                    && (this.crop_drag.is_some()
                        || this
                            .pending_gesture
                            .as_ref()
                            .is_some_and(|gesture| gesture.tool == ToolId::Crop));
                if crop_gesture {
                    this.cancel_crop_gesture(cx);
                } else {
                    this.cancel_canvas_gesture(cx);
                }
            }
            this.release_navigation(Some(window), cx);
        });
        app._window_watch.push(focus_out);
        // Only a settings-backed launch owns the real app cache; a test mount
        // injects its own root through `new_with_cache_root`.
        app.autosave_cache_root = cache_root;
        app.apply_startup_locale();
        app.start_autosave_timer(cx);
        app.load_recent_files(cx);
        app.load_font_preferences(cx);
        // The shortcuts are window-global: they must fire wherever focus sits,
        // so they are registered on the app rather than on a focusable element.
        // A modal or loading window owns the keyboard: file shortcuts stand down.
        register_modal_guarded_action::<SaveDocument>(cx, App::save_document_action);
        register_modal_guarded_action::<NewDocumentAction>(cx, App::new_document_action);
        register_global_action::<ToggleSidePanelsAction>(cx, App::toggle_side_panels_action);
        register_guarded_action::<canvas_input::ToggleChromeAction>(cx, App::toggle_chrome_action);
        register_modal_guarded_action::<SaveDocumentAs>(cx, App::save_document_as_action);
        register_modal_guarded_action::<OpenDocument>(cx, App::open_document_action);
        register_modal_guarded_action::<ExportDocument>(cx, App::export_document_action);
        register_modal_guarded_action::<PrintDocument>(cx, App::print_document_action);
        register_modal_guarded_action::<CloseDocument>(cx, App::close_document_action);
        register_guarded_action::<canvas_input::SetCanvasTool>(cx, App::set_canvas_tool_action);
        register_guarded_action::<canvas_input::ToggleSelectionShape>(
            cx,
            App::toggle_selection_shape_action,
        );
        register_guarded_action::<canvas_input::DecreaseBrushSize>(
            cx,
            App::decrease_brush_size_action,
        );
        register_guarded_action::<canvas_input::IncreaseBrushSize>(
            cx,
            App::increase_brush_size_action,
        );
        register_guarded_action::<canvas_input::DecreaseBrushHardness>(
            cx,
            App::decrease_brush_hardness_action,
        );
        register_guarded_action::<canvas_input::IncreaseBrushHardness>(
            cx,
            App::increase_brush_hardness_action,
        );
        register_global_action::<layer_nav::LayersPanelMoveUp>(
            cx,
            App::layers_panel_move_up_action,
        );
        register_global_action::<layer_nav::LayersPanelMoveDown>(
            cx,
            App::layers_panel_move_down_action,
        );
        register_global_action::<layer_nav::LayersPanelExtendUp>(
            cx,
            App::layers_panel_extend_up_action,
        );
        register_global_action::<layer_nav::LayersPanelExtendDown>(
            cx,
            App::layers_panel_extend_down_action,
        );
        register_global_action::<layer_nav::LayersPanelToggleVisibility>(
            cx,
            App::layers_panel_toggle_visibility_action,
        );
        register_global_action::<layer_nav::LayersPanelToggleLock>(
            cx,
            App::layers_panel_toggle_lock_action,
        );
        register_global_action::<layer_nav::LayersPanelSelectAll>(
            cx,
            App::layers_panel_select_all_action,
        );
        register_global_action::<layer_nav::LayersPanelFirst>(cx, App::layers_panel_first_action);
        register_global_action::<layer_nav::LayersPanelLast>(cx, App::layers_panel_last_action);
        register_global_action::<layer_tab::LayerDockTabSwitch>(
            cx,
            App::layer_dock_tab_switch_action,
        );
        register_guarded_action::<canvas_input::CancelCanvasGesture>(
            cx,
            App::cancel_canvas_gesture_action,
        );
        register_global_action::<history::UndoDocument>(cx, |app, _, cx| {
            app.history_shortcut(false, cx);
        });
        register_global_action::<history::RedoDocument>(cx, |app, _, cx| {
            app.history_shortcut(true, cx);
        });
        register_guarded_action::<color_picker::SwapColorsAction>(cx, App::swap_colors_action);
        register_guarded_action::<color_picker::ResetColorsAction>(cx, App::reset_colors_action);
        register_guarded_action::<documents::NextDocumentTab>(cx, App::next_document_tab_action);
        register_guarded_action::<documents::PreviousDocumentTab>(
            cx,
            App::previous_document_tab_action,
        );
        register_guarded_action::<viewport::ZoomInAction>(cx, App::zoom_in_action);
        register_guarded_action::<viewport::ZoomOutAction>(cx, App::zoom_out_action);
        register_guarded_action::<viewport::FitToScreenAction>(cx, App::fit_to_screen_action);
        register_guarded_action::<viewport::ActualSizeAction>(cx, App::actual_size_action);
        register_guarded_action::<viewport::ZoomToSelectionAction>(
            cx,
            App::zoom_to_selection_action,
        );
        register_guarded_action::<crop::ApplyCropAction>(cx, App::apply_crop_action);
        register_guarded_action::<crop::NudgeCropLeft>(cx, App::nudge_crop_left);
        register_guarded_action::<crop::NudgeCropRight>(cx, App::nudge_crop_right);
        register_guarded_action::<crop::NudgeCropUp>(cx, App::nudge_crop_up);
        register_guarded_action::<crop::NudgeCropDown>(cx, App::nudge_crop_down);
        register_guarded_action::<crop::NudgeCropLeftLarge>(cx, App::nudge_crop_left_large);
        register_guarded_action::<crop::NudgeCropRightLarge>(cx, App::nudge_crop_right_large);
        register_guarded_action::<crop::NudgeCropUpLarge>(cx, App::nudge_crop_up_large);
        register_guarded_action::<crop::NudgeCropDownLarge>(cx, App::nudge_crop_down_large);
        register_guarded_action::<layers::SetLayerOpacityDigit>(
            cx,
            App::set_layer_opacity_digit_action,
        );
        register_guarded_action::<layers::MoveLayerUpAction>(cx, App::move_layer_up_action);
        register_guarded_action::<layers::MoveLayerDownAction>(cx, App::move_layer_down_action);
        register_guarded_action::<layers::MoveLayerToTopAction>(cx, App::move_layer_to_top_action);
        register_guarded_action::<layers::MoveLayerToBottomAction>(
            cx,
            App::move_layer_to_bottom_action,
        );
        register_guarded_action::<layers::FlipLayerHorizontalAction>(
            cx,
            App::flip_layer_horizontal_action,
        );
        register_guarded_action::<layers::FlipLayerVerticalAction>(
            cx,
            App::flip_layer_vertical_action,
        );
        register_guarded_action::<layers::DuplicateLayerAction>(cx, App::duplicate_layer_action);
        register_guarded_action::<layers::NewLayerAction>(cx, App::new_layer_action);
        register_guarded_action::<layers::SelectAllLayersAction>(cx, App::select_all_layers_action);
        register_guarded_action::<layers::StampVisibleAction>(cx, App::stamp_visible_action);
        register_guarded_action::<tool_settings::ToggleSnapAction>(cx, App::toggle_snap_action);
        register_guarded_action::<layers::MergeLayerDownAction>(cx, App::merge_layer_down_action);
        register_guarded_action::<layers::FlattenDocumentAction>(cx, App::flatten_document_action);
        register_guarded_action::<selection::SelectAllAction>(cx, App::select_all_action);
        register_guarded_action::<selection::DeselectAction>(cx, App::deselect_action);
        register_guarded_action::<selection::ToggleSelectionEditModeAction>(
            cx,
            App::toggle_selection_edit_mode_action,
        );
        register_guarded_action::<selection::InvertSelectionAction>(
            cx,
            App::invert_selection_action,
        );
        register_guarded_action::<selection::CopySelectionAction>(cx, App::copy_selection_action);
        register_guarded_action::<selection::CutSelectionAction>(cx, App::cut_selection_action);
        register_guarded_action::<selection::PasteSelectionAction>(cx, App::paste_selection_action);
        register_guarded_action::<selection::DeleteSelectionAction>(
            cx,
            App::delete_selection_action,
        );
        register_guarded_action::<FillForegroundAction>(cx, App::fill_foreground_action);
        register_guarded_action::<FillBackgroundAction>(cx, App::fill_background_action);
        for path in open_paths.into_iter().take(super::cross_doc::MAX_DOCUMENTS) {
            let result = match app.file_io.clone() {
                Some(file_io) => app.open_startup_item(&path, file_io.as_ref(), cx),
                None => app.open_startup_path(&path, cx),
            };
            if let Err(error) = result {
                eprintln!("photrez: startup document was not opened: {error}");
            }
        }
        // The recovery prompt comes after the explicit open: a document the
        // user asked for by name is on screen before an offer they did not ask
        // for can cover it.
        app.prepare_startup_recovery(cx);
        app
    }
}
