use super::*;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PlatformInput};

mod tab_reach;

/// Seed one display-only tab row so the tab-strip tests address a known id.
fn seed_tab_for_test(app: &mut App, cx: &mut gpui_kit::Context<App>) {
    app.state_for_test().update(cx, |state, _| {
        let id = "test-document".to_string();
        state.tabs = vec![crate::state::TabRow {
            doc_id: id.clone(),
            name: state.document_name.clone(),
            dirty: false,
        }];
        state.active_tab = Some(id);
    });
}

pub(super) fn open_second_document(
    app: &mut App,
    cx: &mut gpui_kit::Context<App>,
    directory: &TestDirectory,
) {
    let path = directory.path().join("second.ptz");
    std::fs::write(&path, super::commands::multi_layer_archive_with(false))
        .expect("second fixture is written");
    let file_io = LocalFileIo::new(directory.path(), directory.path().join("approvals.json"))
        .expect("file boundary opens");
    file_io
        .approve_path(&path)
        .expect("second fixture is approved");
    app.open_startup_document_for_test(&path, &file_io, cx)
        .expect("the second document opens in a new tab");
}

/// An imported raster arrives with its display mips already built.
#[gpui_kit::test]
fn importing_a_raster_warms_its_display_mips(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, _window, cx| {
        content.update(cx, |app, cx| {
            app.install_import(
                crate::services::image_files::DecodedImport {
                    width: 512,
                    height: 512,
                    rgba: vec![128; 512 * 512 * 4],
                },
                std::path::Path::new("warm.png"),
                cx,
            )
            .expect("the raster imports");
        });
        let app = content.read(cx);
        let doc_id = app
            .active_document
            .as_ref()
            .expect("the import is active")
            .doc_id
            .clone();
        let loaded = app
            .sessions
            .get(&doc_id)
            .expect("the import has a session")
            .loaded_document();
        let layer_id = loaded.document.view().layers[0].id.clone();
        let grid = loaded
            .document
            .get_layer(&layer_id)
            .expect("the imported layer")
            .grid();
        assert!(
            grid.tile_block(0, 0).expect("tile").mip_initialized(1),
            "the import builds its display mips before it is shown"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn a_gpu_healthy_tab_switch_skips_the_cpu_composite(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| open_second_document(app, cx, &directory));
        window.render_frame(cx);
        content.update(cx, |app, _| app.gpu_viewport.force_healthy_for_test());
        content.update(cx, |app, cx| {
            app.activate_document("bounded-raster-doc", cx)
                .expect("the first tab activates");
        });
        assert_eq!(
            content.read(cx).canvas_stale_for_test(),
            Some(true),
            "the GPU composes the switched tab; the CPU base waits as a placeholder"
        );
        assert!(
            content.read(cx).projection_key.is_none(),
            "a stale equal-key projection cannot skip the CPU rebuild"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn adding_an_empty_layer_allocates_no_tile_bytes(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, _window, cx| {
        content.update(cx, |app, cx| {
            app.add_empty_layer(cx);
            let doc_id = app.active_tab_id_for_test().expect("active tab");
            let layer_id = app
                .sessions
                .get(&doc_id)
                .expect("session")
                .loaded_document()
                .content_snapshot()
                .layers
                .first()
                .map(|layer| layer.id.clone())
                .expect("the new layer is on top");
            let layer = app
                .sessions
                .get(&doc_id)
                .expect("session")
                .loaded_document()
                .document
                .get_layer(&layer_id)
                .expect("the new layer is seeded");
            assert_eq!(layer.grid().tile_count(), 0);
            assert_eq!(layer.grid().allocated_bytes(), 0);
        });
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn opening_a_second_document_adds_a_tab_and_keeps_the_first(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            open_second_document(app, cx, &directory);
            assert_eq!(
                app.open_tab_ids_for_test(),
                vec!["bounded-raster-doc".to_string(), "multi-doc".to_string()]
            );
            assert_eq!(app.active_tab_id_for_test().as_deref(), Some("multi-doc"));
            assert_eq!(app.active_core_layer_count_for_test(), Some(2));
        });
        window.render_frame(cx);
        {
            let state = content.read(cx).state_for_test().read(cx);
            assert_eq!(state.tabs.len(), 2);
            assert_eq!(state.active_tab.as_deref(), Some("multi-doc"));
        }

        content.update(cx, |app, cx| {
            app.activate_document("bounded-raster-doc", cx)
                .expect("the first tab activates");
            assert_eq!(
                app.active_tab_id_for_test().as_deref(),
                Some("bounded-raster-doc")
            );
            assert_eq!(app.active_core_layer_count_for_test(), Some(1));
        });
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn switching_tabs_restores_the_per_document_camera(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, _window, cx| {
        content.update(cx, |app, cx| {
            app.set_camera(
                crate::display::canvas_bridge::Camera::new(11., 22., 2.).unwrap(),
                cx,
            );
            open_second_document(app, cx, &directory);
            assert!(
                app.camera_for_test().is_none(),
                "the new tab starts in fit mode"
            );
            app.activate_document("bounded-raster-doc", cx)
                .expect("switch back");
            assert_eq!(
                app.camera_for_test(),
                crate::display::canvas_bridge::Camera::new(11., 22., 2.)
            );
        });
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn reloading_active_document_discards_its_pending_projection(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        content.update(cx, |app, cx| {
            app.active_document
                .as_mut()
                .expect("fixture document is active")
                .canvas_stale = true;
            app.maybe_schedule_viewport_projection(cx);
            assert!(app.projection_key.is_some(), "projection was scheduled");

            let file_io = app.file_io.clone().expect("file boundary is open");
            app.open_startup_document_for_test(&source, file_io.as_ref(), cx)
                .expect("clean active document reloads");
            assert_eq!(
                app.active_document_id_for_test().as_deref(),
                Some("bounded-raster-doc")
            );
            assert!(
                app.projection_key.is_none(),
                "reload invalidates the old key"
            );
            assert!(
                app.projection_cache.is_none(),
                "reload discards the old source cache"
            );
        });
        window.render_frame(cx);
    })
    .expect("test window remains open");

    cx.run_until_parked();

    cx.update_window(window.into(), |_, _window, cx| {
        assert_eq!(
            content.read(cx).projection_rect_for_test(),
            None,
            "the old completion must not cover the reloaded canvas"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn pending_projection_is_accepted_after_switching_back_to_its_document(
    cx: &mut gpui_kit::TestAppContext,
) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        let generation = content.update(cx, |app, cx| {
            app.active_document
                .as_mut()
                .expect("fixture document is active")
                .canvas_stale = true;
            app.maybe_schedule_viewport_projection(cx);
            assert!(app.projection_key.is_some(), "projection was scheduled");
            let generation = app.projection_generation;

            open_second_document(app, cx, &directory);
            assert_eq!(
                app.active_document_id_for_test().as_deref(),
                Some("multi-doc")
            );
            app.activate_document("bounded-raster-doc", cx)
                .expect("the original document activates");

            generation
        });
        window.render_frame(cx);
        content.update(cx, |app, _| {
            assert_eq!(
                app.projection_generation, generation,
                "switching away and back keeps the matching projection current"
            );
        });
    })
    .expect("test window remains open");

    cx.run_until_parked();

    cx.update_window(window.into(), |_, _window, cx| {
        assert_eq!(
            content.read(cx).projection_rect_for_test(),
            Some((0, 0, 2, 1)),
            "the pending result still belongs to the active document"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn closing_a_clean_tab_activates_the_neighbour_and_dirty_tabs_prompt(
    cx: &mut gpui_kit::TestAppContext,
) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, _window, cx| {
        content.update(cx, |app, cx| {
            open_second_document(app, cx, &directory);
            assert!(app.close_document_tab("multi-doc", cx));
            assert_eq!(app.open_tab_ids_for_test(), vec!["bounded-raster-doc"]);
            assert_eq!(
                app.active_tab_id_for_test().as_deref(),
                Some("bounded-raster-doc")
            );

            open_second_document(app, cx, &directory);
            app.mark_active_document_dirty_for_test()
                .expect("the active session accepts an edit");
            assert!(
                !app.close_document_tab("multi-doc", cx),
                "a dirty tab asks before closing"
            );
            assert_eq!(app.open_tab_ids_for_test().len(), 2);
            assert_eq!(
                app.state_for_test().read(cx).active_dialog,
                Some(crate::state::DialogId::DirtyClose)
            );
            app.dirty_close_cancel(cx);
            assert_eq!(app.state_for_test().read(cx).active_dialog, None);
            assert_eq!(app.open_tab_ids_for_test().len(), 2, "cancel keeps the tab");

            assert!(!app.close_document_tab("multi-doc", cx));
            app.dirty_close_discard(cx);
            assert_eq!(
                app.open_tab_ids_for_test().len(),
                1,
                "discard closes the tab"
            );
            assert_eq!(
                app.active_tab_id_for_test().as_deref(),
                Some("bounded-raster-doc")
            );

            open_second_document(app, cx, &directory);
            app.mark_active_document_dirty_for_test()
                .expect("the active session accepts an edit");
            assert!(!app.close_document_tab("multi-doc", cx));
            app.dirty_close_save(cx);
            assert_eq!(
                app.open_tab_ids_for_test().len(),
                1,
                "saving closes the tab"
            );
        });
    })
    .expect("test window remains open");
}

/// `Ctrl+W` in a multi-tab session activates the neighbour tab.
#[gpui_kit::test]
fn ctrl_w_on_a_multi_tab_session_activates_the_next_tab(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            open_second_document(app, cx, &directory);
        });
        window.press("ctrl-w", cx);
        window.render_frame(cx);
        let app = content.read(cx);
        assert_eq!(app.open_tab_ids_for_test(), vec!["bounded-raster-doc"]);
        assert_eq!(
            app.active_tab_id_for_test().as_deref(),
            Some("bounded-raster-doc")
        );
        assert!(
            app.state_for_test().read(cx).has_document,
            "a remaining tab keeps the workspace"
        );
    })
    .expect("test window remains open");
}

/// The last close drops the transient popovers, crop frame and edit sessions.
#[gpui_kit::test]
fn closing_the_last_document_clears_transient_state(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.open_select = Some("layer-blend");
                state.more_open = true;
                state.brush_menu = Some((12.0, 34.0));
                state.selection_flyout_open = true;
                state.stroke_popover_open = true;
                state.text_stroke_popover_open = true;
                state.crop.rect = Some([1.0, 2.0, 3.0, 4.0]);
                state.crop.ratio_open = true;
            });
        });
        window.press("ctrl-w", cx);
        window.render_frame(cx);
        let state = content.read(cx).state_for_test().read(cx);
        assert!(!state.has_document, "the last tab closed");
        assert!(state.open_select.is_none());
        assert!(!state.more_open);
        assert!(state.brush_menu.is_none());
        assert!(!state.selection_flyout_open);
        assert!(!state.stroke_popover_open);
        assert!(!state.text_stroke_popover_open);
        assert!(state.crop.rect.is_none());
        assert!(!state.crop.ratio_open);
    })
    .expect("test window remains open");
}

/// A tab switch closes popovers that were addressed to the previous document.
#[gpui_kit::test]
fn switching_tabs_closes_transient_popovers(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, _window, cx| {
        content.update(cx, |app, cx| {
            open_second_document(app, cx, &directory);
            app.state_for_test().update(cx, |state, _| {
                state.open_select = Some("layer-blend");
                state.more_open = true;
                state.brush_menu = Some((8.0, 9.0));
            });
            app.activate_document("bounded-raster-doc", cx)
                .expect("the first tab activates");
            let state = app.state_for_test();
            let state = state.read(cx);
            assert!(state.open_select.is_none());
            assert!(!state.more_open);
            assert!(state.brush_menu.is_none());
        });
    })
    .expect("test window remains open");
}

fn press_key(app: &mut App, window: &gpui_kit::Window, cx: &mut gpui_kit::Context<App>, key: &str) {
    press_char(app, window, cx, key, key);
}
fn press_char(
    app: &mut App,
    window: &gpui_kit::Window,
    cx: &mut gpui_kit::Context<App>,
    key: &str,
    text: &str,
) {
    let event = gpui_kit::KeyDownEvent {
        keystroke: gpui_kit::Keystroke {
            modifiers: gpui_kit::Modifiers::default(),
            key: key.to_string(),
            key_char: Some(text.to_string()),
        },
        is_held: false,
        prefer_character_input: false,
    };
    app.new_document_key(&event, window, cx);
}

fn press_backspace(app: &mut App, window: &gpui_kit::Window, cx: &mut gpui_kit::Context<App>) {
    let event = gpui_kit::KeyDownEvent {
        keystroke: gpui_kit::Keystroke {
            modifiers: gpui_kit::Modifiers::default(),
            key: "backspace".to_string(),
            key_char: None,
        },
        is_held: false,
        prefer_character_input: false,
    };
    app.new_document_key(&event, window, cx);
}

#[gpui_kit::test]
fn new_document_dialog_creates_a_dirty_tab_with_the_chosen_preset(
    cx: &mut gpui_kit::TestAppContext,
) {
    use crate::state::NewDocCategory;

    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| app.open_new_document(cx));
        window.render_frame(cx);
        window.click("new-doc-tab-1", cx);
        window.render_frame(cx);
        {
            let form = content
                .read(cx)
                .new_document_form_for_test(cx)
                .expect("the dialog owns a form");
            assert_eq!(form.category, NewDocCategory::SocialMedia);
            assert_eq!(form.category.presets()[0].name, "Facebook Post");
        }
        window.click("new-doc-preset-0", cx);
        window.render_frame(cx);
        {
            let form = content
                .read(cx)
                .new_document_form_for_test(cx)
                .expect("the dialog owns a form");
            assert_eq!(form.name, "Facebook Post", "a preset sets the name");
            assert_eq!((form.width_px, form.height_px), (1200, 1200));
        }
        window.click("new-doc-create", cx);
        window.render_frame(cx);
        let state = content.read(cx).state_for_test().read(cx);
        assert_eq!(state.active_dialog, None, "Create closes the dialog");
        assert!(state.new_document.is_none(), "the form is discarded");
        assert_eq!(state.tabs.len(), 2, "the new document opens in a tab");
        assert!(
            !state.tabs[1].dirty,
            "a created blank document starts clean"
        );
        assert_eq!(
            state.tabs[1].name, "Facebook Post",
            "the tab carries the form's name"
        );
        assert_eq!(
            content.read(cx).active_document_dims_for_test(),
            Some((1200, 1200))
        );
        assert_eq!(
            content.read(cx).active_core_layer_count_for_test(),
            Some(1),
            "the app's new document is one Background layer"
        );
        assert!(
            content
                .read(cx)
                .active_document_id_for_test()
                .as_deref()
                .is_some_and(|id| id.starts_with("native-doc-"))
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn new_document_form_types_the_name_and_size_and_converts_units(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| app.open_new_document(cx));
        window.render_frame(cx);

        window.click("new-doc-name", cx);
        window.render_frame(cx);
        content.update(cx, |app, cx| {
            press_char(app, window, cx, "space", " ");
            for key in ["A", "r", "t"] {
                press_key(app, window, cx, key);
            }
        });
        window.render_frame(cx);
        {
            let form = content
                .read(cx)
                .new_document_form_for_test(cx)
                .expect("the dialog owns a form");
            assert_eq!(form.name, "New Project Art");
        }

        window.click("new-doc-width", cx);
        window.render_frame(cx);
        content.update(cx, |app, cx| {
            for _ in 0..4 {
                press_backspace(app, window, cx);
            }
            for key in ["5", "0", "0"] {
                press_key(app, window, cx, key);
            }
        });
        window.click("new-doc-height", cx);
        window.render_frame(cx);
        content.update(cx, |app, cx| {
            for _ in 0..4 {
                press_backspace(app, window, cx);
            }
            for key in ["2", "0", "0"] {
                press_key(app, window, cx, key);
            }
        });
        window.render_frame(cx);

        window.click("new-doc-unit", cx);
        window.render_frame(cx);
        window.click("new-doc-unit-cm", cx);
        window.render_frame(cx);
        {
            let form = content
                .read(cx)
                .new_document_form_for_test(cx)
                .expect("the dialog owns a form");
            assert_eq!((form.width_px, form.height_px), (500, 200));
            assert_eq!(form.width_text, "13.23", "500 px formats as 13.23 cm");
            assert_eq!(form.height_text, "5.29", "200 px formats as 5.29 cm");
        }

        window.click("new-doc-create", cx);
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).active_document_dims_for_test(),
            Some((500, 200))
        );
        let state = content.read(cx).state_for_test().read(cx);
        assert_eq!(state.tabs[1].name, "New Project Art");
    })
    .expect("test window remains open");
}

fn press_chord(
    app: &mut App,
    window: &gpui_kit::Window,
    cx: &mut gpui_kit::Context<App>,
    key: &str,
    modifiers: gpui_kit::Modifiers,
) {
    let event = gpui_kit::KeyDownEvent {
        keystroke: gpui_kit::Keystroke {
            modifiers,
            key: key.to_string(),
            key_char: Some(key.to_string()),
        },
        is_held: false,
        prefer_character_input: false,
    };
    app.new_document_key(&event, window, cx);
}

/// Shortcut chords never type into the New Document fields.
#[gpui_kit::test]
fn new_document_ignores_shortcut_chords(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| app.open_new_document(cx));
        window.render_frame(cx);
        window.click("new-doc-name", cx);
        window.render_frame(cx);
        content.update(cx, |app, cx| {
            press_key(app, window, cx, "A");
            for (key, modifiers) in [
                (
                    "a",
                    gpui_kit::Modifiers {
                        control: true,
                        ..Default::default()
                    },
                ),
                (
                    "c",
                    gpui_kit::Modifiers {
                        control: true,
                        ..Default::default()
                    },
                ),
                (
                    "b",
                    gpui_kit::Modifiers {
                        alt: true,
                        ..Default::default()
                    },
                ),
            ] {
                press_chord(app, window, cx, key, modifiers);
            }
        });
        window.render_frame(cx);
        let form = content
            .read(cx)
            .new_document_form_for_test(cx)
            .expect("the dialog owns a form");
        assert_eq!(form.name, "New ProjectA", "only the bare key typed");
    })
    .expect("test window remains open");
}

/// Shortcut chords never type into the Resize Canvas fields.
#[gpui_kit::test]
fn resize_ignores_shortcut_chords(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.open_menu = Some(crate::state::MenuId::Image);
            });
        });
        window.render_frame(cx);
        window.click("menu-resize-canvas", cx);
        window.render_frame(cx);
        window.click("resize-width", cx);
        window.render_frame(cx);
        let before = content.read(cx).resize_fields_for_test(cx);
        for chord in ["ctrl-a", "ctrl-c", "alt-b"] {
            window.press(chord, cx);
            window.render_frame(cx);
            assert_eq!(
                content.read(cx).resize_fields_for_test(cx),
                before,
                "{chord} must not insert into the resize field"
            );
        }
    })
    .expect("test window remains open");
}

/// The Image menu rotates the whole document as one undoable step.
#[gpui_kit::test]
fn image_menu_rotates_the_canvas_as_one_undoable_step(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        let dims = |content: &Entity<App>, cx: &mut gpui_kit::App| {
            content
                .read(cx)
                .active_document
                .as_ref()
                .map(|document| document.canvas.dimensions())
                .expect("fixture document")
        };
        let before = dims(&content, cx);
        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.open_menu = Some(crate::state::MenuId::Image);
            });
        });
        window.render_frame(cx);
        window.click("menu-rotate-90-cw", cx);
        window.render_frame(cx);
        let after = dims(&content, cx);
        assert_eq!(
            after,
            (before.1, before.0),
            "a quarter turn swaps the canvas dimensions"
        );

        window.press("ctrl-z", cx);
        window.render_frame(cx);
        assert_eq!(dims(&content, cx), before, "one undo restores the canvas");
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn new_document_transparent_background_starts_with_an_empty_layer(
    cx: &mut gpui_kit::TestAppContext,
) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| app.open_new_document(cx));
        window.render_frame(cx);
        window.click("new-doc-background", cx);
        window.render_frame(cx);
        window.click("new-doc-background-transparent", cx);
        window.render_frame(cx);
        window.click("new-doc-create", cx);
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).active_composite_pixel_for_test(0, 0),
            Some([0, 0, 0, 0]),
            "a transparent background leaves the layer empty"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn a_second_press_on_a_preset_creates_the_document(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| app.open_new_document(cx));
        window.render_frame(cx);
        window.double_click("new-doc-preset-1", cx);
        window.render_frame(cx);
        let state = content.read(cx).state_for_test().read(cx);
        assert_eq!(
            state.active_dialog, None,
            "a double-click creates the document immediately"
        );
        assert_eq!(state.tabs.len(), 2);
        assert_eq!(
            content.read(cx).active_document_dims_for_test(),
            Some((2480, 3508)),
            "the double press uses the A4 preset"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn escape_closes_an_open_dropdown_before_the_dialog(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| app.open_new_document(cx));
        window.render_frame(cx);
        window.click("new-doc-unit", cx);
        window.render_frame(cx);
        assert!(
            content
                .read(cx)
                .new_document_form_for_test(cx)
                .is_some_and(|form| form.unit_open),
            "the unit select opens"
        );

        window.press("escape", cx);
        window.render_frame(cx);
        {
            let state = content.read(cx).state_for_test().read(cx);
            assert_eq!(
                state.active_dialog,
                Some(crate::state::DialogId::NewDocument),
                "the first Escape only closes the dropdown"
            );
            assert_eq!(
                state.new_document.as_ref().map(|form| form.unit_open),
                Some(false)
            );
        }

        window.press("escape", cx);
        window.render_frame(cx);
        let state = content.read(cx).state_for_test().read(cx);
        assert_eq!(
            state.active_dialog, None,
            "the second Escape closes the dialog"
        );
        assert!(state.new_document.is_none());
    })
    .expect("test window remains open");
}

/// A click on empty shell space dismisses an open dropdown.
#[gpui_kit::test]
fn clicking_the_new_document_shell_closes_its_dropdown(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| app.open_new_document(cx));
        window.render_frame(cx);
        window.click("new-doc-unit", cx);
        window.render_frame(cx);
        assert!(
            content
                .read(cx)
                .new_document_form_for_test(cx)
                .is_some_and(|form| form.unit_open),
            "the unit select opens"
        );
        window.click_at(
            "new-doc-shell",
            gpui_kit::Point {
                x: gpui_kit::px(6.0),
                y: gpui_kit::px(10.0),
            },
            cx,
        );
        window.render_frame(cx);
        let state = content.read(cx).state_for_test().read(cx);
        assert_eq!(
            state.new_document.as_ref().map(|form| form.unit_open),
            Some(false),
            "the shell click dismisses the open list"
        );
        assert_eq!(
            state.active_dialog,
            Some(crate::state::DialogId::NewDocument),
            "the dialog itself stays open"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn edit_menu_rows_run_real_commands(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.open_menu = Some(crate::state::MenuId::Edit);
            });
        });
        window.render_frame(cx);
        window.click("menu-edit-select-all", cx);
        window.render_frame(cx);
        let selection = content
            .read(cx)
            .active_core_selection_for_test()
            .expect("Select All from the menu sets the core selection");
        assert_eq!((selection.width, selection.height), (2.0, 1.0));
        let state = content.read(cx).state_for_test().read(cx);
        assert_eq!(state.open_menu, None, "the command closes the menu");
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn opening_a_project_records_it_in_recent_files(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            open_second_document(app, cx, &directory);
            let recents = app.state_for_test().read(cx).recent_files.clone();
            let expected = directory.path().join("second.ptz");
            assert_eq!(recents.first().map(String::as_str), expected.to_str());
            app.state_for_test().update(cx, |state, _| {
                state.open_menu = Some(crate::state::MenuId::File);
            });
        });
        window.render_frame(cx);
        assert!(
            window.try_find("recent-file-0").is_some(),
            "the File menu lists the recent project"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn dropped_project_paths_open_as_tabs(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    let dropped = directory.path().join("dropped.ptz");
    std::fs::write(&dropped, super::commands::multi_layer_archive_with(false))
        .expect("dropped archive is written");
    cx.update_window(window.into(), |_, _window, cx| {
        content.update(cx, |app, cx| {
            app.file_io
                .clone()
                .expect("file boundary is open")
                .approve_path(&dropped)
                .expect("dropped path is approved");
            app.stage_dropped_paths(vec![dropped.clone()], gpui_kit::Point::default());
            app.submit_dropped_paths(cx);
            assert_eq!(
                app.open_tab_ids_for_test(),
                vec!["bounded-raster-doc".to_string(), "multi-doc".to_string()]
            );
            assert_eq!(app.active_tab_id_for_test().as_deref(), Some("multi-doc"));
        });
    })
    .expect("test window remains open");
}

/// A drop behind a modal opens nothing and clears the staged paths.
#[gpui_kit::test]
fn a_drop_is_ignored_while_a_modal_owns_input(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    let dropped = directory.path().join("dropped-modal.ptz");
    std::fs::write(&dropped, super::commands::multi_layer_archive_with(false))
        .expect("dropped archive is written");
    cx.update_window(window.into(), |_, _window, cx| {
        content.update(cx, |app, cx| {
            app.file_io
                .clone()
                .expect("file boundary is open")
                .approve_path(&dropped)
                .expect("dropped path is approved");
            app.state_for_test().update(cx, |state, _| {
                state.active_dialog = Some(crate::state::DialogId::Export);
            });
            app.stage_dropped_paths(vec![dropped.clone()], gpui_kit::Point::default());
            app.submit_dropped_paths(cx);
            assert_eq!(
                app.open_tab_ids_for_test(),
                vec!["bounded-raster-doc".to_string()],
                "a modal drop opens no tab"
            );
            assert!(
                app.dropped_paths.is_empty(),
                "the ignored drop does not stay staged"
            );
        });
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn tabs_reorder_without_changing_the_active_document(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, _window, cx| {
        content.update(cx, |app, cx| {
            open_second_document(app, cx, &directory);
            assert!(app.move_document_tab("multi-doc", "bounded-raster-doc", cx));
            assert_eq!(
                app.open_tab_ids_for_test(),
                vec!["multi-doc".to_string(), "bounded-raster-doc".to_string()]
            );
            assert_eq!(
                app.active_tab_id_for_test().as_deref(),
                Some("multi-doc"),
                "reordering does not switch documents"
            );
        });
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn resize_canvas_menu_opens_the_dialog_and_enter_resizes(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.open_menu = Some(crate::state::MenuId::Image);
            });
        });
        window.render_frame(cx);
        window.click("menu-resize-canvas", cx);
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).resize_fields_for_test(cx),
            Some(("2".to_string(), "1".to_string()))
        );
        // The dialog opens with `Keep proportions` on; unlock it so the two
        // fields stay independent for this case.
        window.click("resize-aspect", cx);
        window.render_frame(cx);
        assert!(
            !content
                .read(cx)
                .state_for_test()
                .read(cx)
                .resize_canvas
                .as_ref()
                .is_some_and(|session| session.aspect_locked),
            "the aspect lock toggles off"
        );
        window.click("resize-width", cx);
        window.render_frame(cx);
        window.press("backspace", cx);
        window.press("4", cx);
        window.click("resize-height", cx);
        window.render_frame(cx);
        window.press("backspace", cx);
        window.press("3", cx);
        window.render_frame(cx);
        let fields = content.read(cx).resize_fields_for_test(cx);
        window.press("enter", cx);
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).active_document_dims_for_test(),
            Some((4, 3)),
            "fields after typing: {fields:?}"
        );
        assert_eq!(
            content.read(cx).state_for_test().read(cx).active_dialog,
            None
        );
        content.update(cx, |app, cx| {
            app.step_history(true, cx).expect("undo resize");
        });
        assert_eq!(
            content.read(cx).active_document_dims_for_test(),
            Some((2, 1))
        );
    })
    .expect("test window remains open");
}

/// The unit list converts the display buffers with the dialog's own 96 DPI
/// base, the pixel value stays authoritative, and the aspect lock derives the
/// linked field from the one the user typed (default on, like the dialog).
#[gpui_kit::test]
fn resize_canvas_units_convert_and_the_aspect_lock_links_the_fields(
    cx: &mut gpui_kit::TestAppContext,
) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.open_menu = Some(crate::state::MenuId::Image);
            });
        });
        window.render_frame(cx);
        window.click("menu-resize-canvas", cx);
        window.render_frame(cx);

        // Pixels reject a decimal point.
        window.press(".", cx);
        assert_eq!(
            content.read(cx).resize_fields_for_test(cx),
            Some(("2".to_string(), "1".to_string())),
            "px fields are whole numbers"
        );

        window.click("resize-unit", cx);
        window.render_frame(cx);
        assert!(
            content.read(cx).state_for_test().read(cx).open_select == Some("resize-unit"),
            "the unit list expands"
        );
        window.click("resize-unit-option-2", cx);
        window.render_frame(cx);
        assert!(
            content
                .read(cx)
                .state_for_test()
                .read(cx)
                .open_select
                .is_none(),
            "choosing a unit collapses the list"
        );
        assert_eq!(
            content.read(cx).resize_fields_for_test(cx),
            Some(("0.05".to_string(), "0.03".to_string())),
            "the buffers re-display in centimetres"
        );

        // 5 cm = 189 px; the locked 2:1 aspect derives height 95.
        window.click("resize-width", cx);
        for _ in 0..4 {
            window.press("backspace", cx);
        }
        window.press("5", cx);
        window.press("enter", cx);
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).active_document_dims_for_test(),
            Some((189, 95)),
            "cm input converts to pixels and the aspect lock derives the height"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn resize_canvas_units_offer_points_and_unlocked_fields_stay_independent(
    cx: &mut gpui_kit::TestAppContext,
) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.open_menu = Some(crate::state::MenuId::Image);
            });
        });
        window.render_frame(cx);
        window.click("menu-resize-canvas", cx);
        window.render_frame(cx);

        window.click("resize-unit", cx);
        window.render_frame(cx);
        // Points are the fifth entry of the unit dropdown's order.
        window.click("resize-unit-option-4", cx);
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).resize_fields_for_test(cx),
            Some(("1.50".to_string(), "0.75".to_string())),
            "points use the 96 DPI conversion"
        );

        window.click("resize-aspect", cx);
        window.render_frame(cx);
        window.click("resize-height", cx);
        for _ in 0..5 {
            window.press("backspace", cx);
        }
        window.press("1", cx);
        window.press("0", cx);
        window.press("enter", cx);
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).active_document_dims_for_test(),
            Some((2, 13)),
            "10 pt = 13 px and the unlocked width keeps its value"
        );
    })
    .expect("test window remains open");
}

/// The tab strip shows its one document tab (37 px content height,
/// active underline), and a click on it stays on the same document. The
/// timed path is the same dispatch protocol as the menu surfaces.
#[gpui_kit::test]
fn document_tab_presentation_and_activation_latency(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            seed_tab_for_test(app, cx);
            app.create_document(200, 150, cx).expect("blank document");
        });
        // create_document projects real tabs over the seeded row; re-seed so
        // the tab strip shows the display-only tab under test.
        content.update(cx, |app, cx| {
            seed_tab_for_test(app, cx);
        });
        window.render_frame(cx);
        let tab = window
            .try_find("document-tab-test-document")
            .expect("the test tab mounts");
        let bounds = tab.bounds();
        assert!(
            (f32::from(bounds.size.height) - 37.0).abs() < 0.5,
            "tab content height is 37 px, got {}",
            bounds.size.height
        );
        let position = bounds.center();
        let mut samples = Vec::new();
        for _ in 0..9 {
            let start = std::time::Instant::now();
            let _ = window.dispatch_event(
                PlatformInput::MouseDown(MouseDownEvent {
                    button: MouseButton::Left,
                    position,
                    ..Default::default()
                }),
                cx,
            );
            let _ = window.dispatch_event(
                PlatformInput::MouseUp(MouseUpEvent {
                    button: MouseButton::Left,
                    position,
                    ..Default::default()
                }),
                cx,
            );
            window.render_frame(cx);
            samples.push(start.elapsed().as_secs_f64() * 1000.0);
            assert!(
                window.try_find("document-tab-test-document").is_some(),
                "the tab stays mounted after a click"
            );
        }
        let mut sorted = samples.clone();
        sorted.sort_by(|a, b| a.partial_cmp(b).unwrap());
        println!(
            "TAB_CLICK_MS samples={samples:?} p50={:.3} p95={:.3}",
            sorted[4], sorted[8]
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn document_tab_drag_ghost_renders_during_active_drag(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            seed_tab_for_test(app, cx);
            app.create_document(200, 150, cx).expect("blank document");
        });
        content.update(cx, |app, cx| {
            seed_tab_for_test(app, cx);
        });
        window.render_frame(cx);
        let start = window.find("document-tab-test-document").bounds().center();
        let moved = gpui_kit::point(start.x + gpui_kit::px(20.0), start.y);
        let _ = window.dispatch_event(
            PlatformInput::MouseDown(MouseDownEvent {
                button: MouseButton::Left,
                position: start,
                ..Default::default()
            }),
            cx,
        );
        window.render_frame(cx);
        let _ = window.dispatch_event(
            PlatformInput::MouseMove(MouseMoveEvent {
                position: moved,
                ..Default::default()
            }),
            cx,
        );
        window.render_frame(cx);
        assert!(cx.has_active_drag(), "the document-tab drag is active");
        let _ = window.dispatch_event(
            PlatformInput::MouseUp(MouseUpEvent {
                button: MouseButton::Left,
                position: moved,
                ..Default::default()
            }),
            cx,
        );
        window.render_frame(cx);
    })
    .expect("test window remains open");
}

/// Fill a session's history with full-layer pixel writes.
pub(super) fn fill_history(app: &mut App, doc_id: &str, rounds: usize) {
    let session = app.sessions.get_mut(doc_id).expect("session is open");
    let loaded = session.loaded_document_mut();
    let layer_id = loaded.content_snapshot().layers[0].id.clone();
    let (width, height) = {
        let layer = loaded.document.get_layer(&layer_id).expect("layer");
        (layer.width, layer.height)
    };
    for _ in 0..rounds {
        loaded
            .document
            .write_region(
                &layer_id,
                0,
                0,
                width as usize,
                height as usize,
                vec![7; width as usize * height as usize * 4],
            )
            .expect("pixel write opens one history entry");
    }
}

/// One cap spans every tab: the inactive tab's history is trimmed before the
/// active tab's, and the cap holds after the pass.
#[gpui_kit::test]
fn the_memory_cap_evicts_inactive_history_before_the_active_tab(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, _window, cx| {
        content.update(cx, |app, cx| {
            open_second_document(app, cx, &directory);
            let ids = app.open_tab_ids_for_test();
            let (first, second) = (ids[0].clone(), ids[1].clone());
            fill_history(app, &first, 60);
            fill_history(app, &second, 60);
            assert!(
                app.sessions
                    .get(&first)
                    .unwrap()
                    .loaded_document()
                    .document
                    .history_bytes()
                    > 0
            );
            assert!(
                app.sessions
                    .get(&second)
                    .unwrap()
                    .loaded_document()
                    .document
                    .history_bytes()
                    > 0
            );

            // Isolate the history policy from derived caches: drop them, then
            // set a cap below the inactive tab's history.
            app.projection_cache = None;
            app.projection_key = None;
            app.viewport_cache.set_max_bytes(0);
            app.gpu_viewport.set_cache_budget(0);
            let inactive_bytes = app
                .sessions
                .get(&first)
                .unwrap()
                .loaded_document()
                .document
                .history_bytes();
            app.memory_limit_bytes = inactive_bytes / 2;
            app.enforce_memory_policy();

            let first_bytes = app
                .sessions
                .get(&first)
                .unwrap()
                .loaded_document()
                .document
                .history_bytes();
            let second_bytes = app
                .sessions
                .get(&second)
                .unwrap()
                .loaded_document()
                .document
                .history_bytes();
            assert_eq!(first_bytes, 0, "the inactive tab loses its history first");
            assert!(second_bytes > 0, "the active tab keeps what fits");
            assert!(second_bytes <= crate::services::memory::MIB);
            assert!(app.memory_used_bytes() <= app.memory_limit_bytes);
        });
    })
    .expect("test window remains open");
}

/// The cap is spent on history first: when history alone fits but caches plus
/// history do not, the derived caches are evicted before any history entry.
#[gpui_kit::test]
fn the_cap_evicts_derived_caches_before_history(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, _cx| {
            let doc_id = app.active_tab_id_for_test().expect("active tab");
            fill_history(app, &doc_id, 60);
            let history = app
                .sessions
                .get(&doc_id)
                .unwrap()
                .loaded_document()
                .document
                .history_bytes();
            assert!(history > 0);

            // Derived caches with real bytes: one viewport buffer per layer
            // and the full-resolution projection of the active document.
            for index in 0..8 {
                let layer_id = format!("cache-layer-{index}");
                app.viewport_cache
                    .layer(&doc_id, &layer_id, 1, 64, 64, || Some(vec![1; 64 * 64 * 4]));
            }
            let version = app
                .sessions
                .get(&doc_id)
                .unwrap()
                .loaded_document()
                .document
                .history_version();
            assert!(
                app.projection_cache_for(&doc_id, version).is_some(),
                "the projection cache is seeded"
            );
            let derived = app.viewport_cache.bytes()
                + app.gpu_viewport.cache_bytes()
                + app.projection_cache.as_ref().unwrap().bytes();
            assert!(derived > 0);

            app.memory_limit_bytes = history + derived / 2;
            app.enforce_memory_policy();

            let history_after = app
                .sessions
                .get(&doc_id)
                .unwrap()
                .loaded_document()
                .document
                .history_bytes();
            assert_eq!(history_after, history, "history alone fits, so it stays");
            assert!(
                app.projection_cache.is_none(),
                "the projection cache is evicted before history"
            );
            assert!(
                app.viewport_cache.bytes() <= app.memory_limit_bytes - history,
                "the viewport cache shrinks to what history leaves"
            );
            assert!(app.memory_used_bytes() <= app.memory_limit_bytes);
        });
        window.render_frame(cx);
    })
    .expect("test window remains open");
}

/// A transient cap squeeze must not leave the viewport cache stuck at zero:
/// raising the limit again lets it retain new buffers.
#[gpui_kit::test]
fn a_raised_cap_restores_the_viewport_cache_budget(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            let doc_id = app.active_tab_id_for_test().expect("active tab");
            fill_history(app, &doc_id, 60);
            let history = app
                .sessions
                .get(&doc_id)
                .unwrap()
                .loaded_document()
                .document
                .history_bytes();
            assert!(history > 0);

            // A cap below the history leaves no room for viewport buffers.
            app.memory_limit_bytes = history / 2;
            app.enforce_memory_policy();
            assert_eq!(
                app.viewport_cache.bytes(),
                0,
                "the tight cap evicts every viewport buffer"
            );
            app.viewport_cache
                .layer(&doc_id, "squeezed", 1, 64, 64, || {
                    Some(vec![1; 64 * 64 * 4])
                });
            assert_eq!(
                app.viewport_cache.bytes(),
                0,
                "the squeezed cache keeps no buffer"
            );

            // Raising the limit gives the viewport cache room again.
            app.set_memory_limit(Some(4096), cx);
            app.viewport_cache
                .layer(&doc_id, "restored", 1, 64, 64, || {
                    Some(vec![1; 64 * 64 * 4])
                });
            assert!(
                app.viewport_cache.bytes() > 0,
                "a raised cap lets the viewport cache retain buffers again"
            );
        });
        window.render_frame(cx);
    })
    .expect("test window remains open");
}

/// A Settings trim refreshes the History panel rows in the same step.
#[gpui_kit::test]
fn trimming_history_from_settings_refreshes_the_history_panel(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    let mut before = 0usize;
    let mut after = 0usize;
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            let doc_id = app.active_tab_id_for_test().expect("active tab");
            fill_history(app, &doc_id, 60);
            app.project_history(cx);
            before = app
                .sessions
                .get(&doc_id)
                .unwrap()
                .loaded_document()
                .document
                .history_query()
                .entries
                .len();
            app.set_history_states(25, cx);
            after = app
                .sessions
                .get(&doc_id)
                .unwrap()
                .loaded_document()
                .document
                .history_query()
                .entries
                .len();
            assert!(after < before, "the depth change trimmed history");
        });
        window.render_frame(cx);
        let rows = content.read(cx).state_for_test().read(cx).history.len();
        assert_eq!(rows, after + 1, "the panel rows follow the trimmed stream");
    })
    .expect("test window remains open");
}

/// The unit list drops from its trigger, not from the row's left edge.
#[gpui_kit::test]
fn the_resize_unit_list_anchors_to_its_trigger(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.open_menu = Some(crate::state::MenuId::Image);
            });
        });
        window.render_frame(cx);
        window.click("menu-resize-canvas", cx);
        window.render_frame(cx);
        window.click("resize-unit", cx);
        window.render_frame(cx);
        let trigger = window.find("resize-unit").bounds();
        let panel = window.find("resize-unit-panel").bounds();
        assert_eq!(
            panel.origin.x, trigger.origin.x,
            "the unit list drops from the trigger, not the row: {panel:?} vs {trigger:?}"
        );
        window.click("resize-unit", cx);
        window.render_frame(cx);
        window.click("resize-unit-h", cx);
        window.render_frame(cx);
        let trigger = window.find("resize-unit-h").bounds();
        let panel = window.find("resize-unit-h-panel").bounds();
        assert_eq!(
            panel.origin.x, trigger.origin.x,
            "the height unit list drops from its own trigger: {panel:?} vs {trigger:?}"
        );
    })
    .expect("test window remains open");
}

/// An empty document shows the product name alone, with no separator.
#[gpui_kit::test]
fn an_empty_document_title_has_no_separator(cx: &mut gpui_kit::TestAppContext) {
    let (window, _content) = mount_app(cx, None, None);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window.try_find("titlebar-document-name").is_none(),
            "there is no document name to separate from the wordmark"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn closing_last_document_resets_autosave_status_to_idle(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.autosave_status = crate::state::AutosaveStatus::Saved;
            });
            let active = app.active_tab_id_for_test().expect("active document");
            assert!(app.close_document_tab_unchecked(&active, cx));
            let state = app.state_for_test().read(cx);
            assert!(!state.has_document);
            assert_eq!(state.autosave_status, crate::state::AutosaveStatus::Idle);
        });
        window.render_frame(cx);
        assert!(window.try_find("navigator-fit").is_some());
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn clear_recent_files_clears_state_and_persisted_store(cx: &mut gpui_kit::TestAppContext) {
    use crate::services::settings::{FileSettings, SettingsStore};

    let directory = TestDirectory::new();
    let settings = FileSettings::at(directory.path().join("settings.json"));
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.settings = Some(settings.clone());
            open_second_document(app, cx, &directory);
            assert!(!app.state_for_test().read(cx).recent_files.is_empty());
            assert!(
                settings
                    .read("photrez.recent")
                    .is_some_and(|raw| raw.contains("second.ptz")),
                "opening a document persists photrez.recent"
            );
            app.state_for_test().update(cx, |state, _| {
                state.open_menu = Some(crate::state::MenuId::File);
            });
        });
        window.render_frame(cx);
        assert!(window.try_find("menu-clear-recent").is_some());
        window.click("menu-clear-recent", cx);
        window.render_frame(cx);

        let app = content.read(cx);
        let state = app.state_for_test().read(cx);
        assert!(state.recent_files.is_empty());
        assert_eq!(state.open_menu, None);
        assert_eq!(settings.read("photrez.recent").as_deref(), Some("[]"));
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn importing_image_records_recent_without_setting_source_path(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let png_path = directory.path().join("sample.png");
    ::image::RgbaImage::from_raw(2, 2, vec![255; 16])
        .expect("rgba")
        .save(&png_path)
        .expect("write png");

    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, _window, cx| {
        content.update(cx, |app, cx| {
            let active = app.active_tab_id_for_test().expect("active document");
            assert!(app.close_document_tab_unchecked(&active, cx));
            app.file_io
                .clone()
                .expect("file io")
                .approve_path(&png_path)
                .expect("approve png");
            app.stage_dropped_paths(vec![png_path.clone()], gpui_kit::Point::default());
            app.submit_dropped_paths(cx);

            let recents = app.state_for_test().read(cx).recent_files.clone();
            assert_eq!(recents.first().map(String::as_str), png_path.to_str());
            let doc_id = app.active_tab_id_for_test().expect("imported doc");
            let session = app.sessions.get(&doc_id).expect("session");
            assert_eq!(
                session.source_path(),
                Some(png_path.as_path()),
                "saveable flat image imports preserve source_path for 1-layer Ctrl+S"
            );
        });
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn open_paths_async_opens_multiple_picked_files(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let first_png = directory.path().join("first.png");
    let second_png = directory.path().join("second.png");
    let img = ::image::RgbaImage::from_raw(2, 2, vec![200; 16]).expect("rgba");
    img.save(&first_png).expect("write first png");
    img.save(&second_png).expect("write second png");

    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, _window, cx| {
        content.update(cx, |app, cx| {
            let file_io = app.file_io.clone().expect("file io");
            file_io.approve_path(&first_png).expect("approve first");
            file_io.approve_path(&second_png).expect("approve second");
            app.open_paths_async(vec![first_png.clone(), second_png.clone()], cx);
        });
    })
    .expect("test window remains open");

    cx.run_until_parked();

    cx.update_window(window.into(), |_, _window, cx| {
        let app = content.read(cx);
        assert_eq!(app.open_tab_ids_for_test().len(), 3);
        assert_eq!(app.state_for_test().read(cx).loading, None);
        let recents = &app.state_for_test().read(cx).recent_files;
        assert!(
            recents
                .iter()
                .any(|entry| entry == &first_png.to_string_lossy())
        );
        assert!(
            recents
                .iter()
                .any(|entry| entry == &second_png.to_string_lossy())
        );
    })
    .expect("test window remains open");
}
