use super::canvas_input::{drag_doc, layer_rows, page, select_layer, set_tool, window_point};
use super::*;
use crate::state::ToolId;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{MouseButton, MouseDownEvent, MouseUpEvent, PlatformInput};

fn open_canvas_menu(
    window: &mut gpui_kit::Window,
    doc: (u32, u32),
    at: (f32, f32),
    cx: &mut gpui_kit::App,
) {
    let (bounds, placement) = page(window, doc);
    let position = window_point(bounds, placement, doc, at.0, at.1);
    let _ = window.dispatch_event(
        PlatformInput::MouseDown(MouseDownEvent {
            button: MouseButton::Right,
            position,
            ..Default::default()
        }),
        cx,
    );
    window.render_frame(cx);
}

#[gpui_kit::test]
fn canvas_menu_disables_rows_without_a_selection_or_clipboard(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(200, 150, cx).expect("blank document");
        });
        window.render_frame(cx);
        open_canvas_menu(window, (200, 150), (100.0, 75.0), cx);
        assert!(
            window.try_find("ctx-paste").is_some(),
            "the right-click menu mounts"
        );
        let layers_before = content.read(cx).state_for_test().read(cx).layers.len();
        window.click("ctx-paste", cx);
        assert_eq!(
            content.read(cx).state_for_test().read(cx).layers.len(),
            layers_before,
            "a disabled Paste inserts nothing"
        );
        assert!(
            content
                .read(cx)
                .state_for_test()
                .read(cx)
                .status_error
                .is_none(),
            "a disabled Paste must not run the command and surface its error"
        );
        window.click("ctx-cut", cx);
        assert!(
            content.read(cx).layer_clipboard_for_test().is_none(),
            "a disabled Cut on the sole Background layer must not fill the clipboard"
        );
        window.click("ctx-deselect", cx);
        assert!(
            content
                .read(cx)
                .state_for_test()
                .read(cx)
                .status_error
                .is_none(),
            "a disabled Deselect must not run with no selection"
        );
        assert!(
            window.try_find("ctx-paste").is_some(),
            "disabled rows leave the menu open"
        );

        content.update(cx, |app, cx| {
            app.state_for_test()
                .update(cx, |state, _| state.context_menu = None);
            app.deselect_all_layers(cx);
        });
        window.render_frame(cx);
        open_canvas_menu(window, (200, 150), (100.0, 75.0), cx);
        window.click("ctx-copy", cx);
        assert!(
            content.read(cx).clipboard_for_test().is_none()
                && content.read(cx).layer_clipboard_for_test().is_none(),
            "a disabled Copy with no selected layer or pixel selection must not fill the clipboard"
        );
        assert!(
            window.try_find("ctx-copy").is_some(),
            "disabled Copy leaves the menu open"
        );
    })
    .expect("test window remains open");
}

/// Document-requiring menu rows disable with no document; shell rows keep working.
#[gpui_kit::test]
fn menus_gate_document_rows_when_no_document_is_open(cx: &mut gpui_kit::TestAppContext) {
    let (window, content) = mount_app(cx, None, None);
    cx.update_window(window.into(), |_, window, cx| {
        for (menu, row) in [
            (crate::state::MenuId::File, "menu-file-print"),
            (crate::state::MenuId::Edit, "menu-edit-select-all"),
            (crate::state::MenuId::Layer, "menu-layer-new"),
            (crate::state::MenuId::Image, "menu-resize-canvas"),
            (crate::state::MenuId::View, "menu-view-zoom-in"),
        ] {
            content.update(cx, |app, cx| {
                app.state_for_test().update(cx, |state, _| {
                    state.open_menu = Some(menu);
                });
                cx.notify();
            });
            window.render_frame(cx);
            window.click(row, cx);
            window.render_frame(cx);
            assert_eq!(
                content.read(cx).state_for_test().read(cx).open_menu,
                Some(menu),
                "{row} is disabled, so it leaves its menu open"
            );
        }
        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.open_menu = Some(crate::state::MenuId::File);
            });
            cx.notify();
        });
        window.render_frame(cx);
        window.click("menu-new-document", cx);
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).state_for_test().read(cx).active_dialog,
            Some(crate::state::DialogId::NewDocument),
            "New Document does not need a document"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn canvas_menu_enables_paste_once_the_clipboard_holds_a_selection(
    cx: &mut gpui_kit::TestAppContext,
) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(200, 150, cx).expect("blank document");
        });
        set_tool(&content, cx, ToolId::Selection, 1.0);
        window.render_frame(cx);
        drag_doc(window, (200, 150), (10.0, 10.0), (60.0, 60.0), cx);
        content.update(cx, |app, cx| {
            app.copy_selection(cx).expect("copy the pixel selection");
        });
        assert!(
            content.read(cx).clipboard_for_test().is_some(),
            "the fixture clipboard holds the copied pixels"
        );
        open_canvas_menu(window, (200, 150), (150.0, 120.0), cx);
        let layers_before = content.read(cx).state_for_test().read(cx).layers.len();
        window.click("ctx-paste", cx);
        assert_eq!(
            content.read(cx).state_for_test().read(cx).layers.len(),
            layers_before + 1,
            "an enabled Paste inserts the clipboard as a layer"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn edit_menu_disables_rows_until_their_state_exists(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(200, 150, cx).expect("blank document");
        });
        super::canvas_input::unlock_background_transform(&content, cx);
        window.render_frame(cx);
        window.click("menus.edit", cx);
        window.render_frame(cx);
        assert!(
            window.try_find("menu-edit-undo").is_some(),
            "the Edit menu opens"
        );
        window.click("menu-edit-paste", cx);
        assert!(
            content
                .read(cx)
                .state_for_test()
                .read(cx)
                .status_error
                .is_none(),
            "a disabled Paste must not run the command"
        );
        assert!(
            window.try_find("menu-edit-paste").is_some(),
            "disabled rows keep the menu open"
        );
        content.update(cx, |app, cx| {
            app.state_for_test()
                .update(cx, |state, _| state.open_menu = None);
            app.nudge_selected_layer(10.0, 0.0, cx).expect("nudge");
        });
        window.render_frame(cx);
        let nudged = content
            .read(cx)
            .selected_transform_for_test(cx)
            .expect("selected layer");
        window.click("menus.edit", cx);
        window.render_frame(cx);
        window.click("menu-edit-undo", cx);
        window.render_frame(cx);
        let undone = content
            .read(cx)
            .selected_transform_for_test(cx)
            .expect("selected layer");
        assert!(
            (undone.0 - (nudged.0 - 10.0)).abs() < 1e-6,
            "Undo is enabled once the history has an entry: {nudged:?} -> {undone:?}"
        );
    })
    .expect("test window remains open");
}

/// Cut/Copy are gated on the active layer carrying a pixel bitmap: a pixel
/// selection alone is not enough when the active layer has no pixels of its
/// own (a shape layer renders from parameters). Selecting the raster layer
/// with the same selection makes Copy live again.
#[gpui_kit::test]
fn canvas_menu_gates_cut_and_copy_on_the_active_layer_bitmap(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(200, 150, cx).expect("blank document");
        });
        set_tool(&content, cx, ToolId::Shape, 1.0);
        window.render_frame(cx);
        drag_doc(window, (200, 150), (100.0, 10.0), (150.0, 50.0), cx);
        let (rows, selected) = super::canvas_input::layer_rows(&content, cx);
        assert_eq!(rows.len(), 2, "the shape adds one layer to the Background");
        let shape = rows
            .iter()
            .find(|row| row.name == "Shape")
            .expect("the shape row exists");
        assert_eq!(selected, shape.id, "a new shape becomes the active layer");

        set_tool(&content, cx, ToolId::Selection, 1.0);
        drag_doc(window, (200, 150), (10.0, 10.0), (60.0, 60.0), cx);
        assert!(
            content.read(cx).pixel_selection_present(),
            "the selection tool commits a pixel selection"
        );
        assert_eq!(
            content.read(cx).state_for_test().read(cx).selected_layer,
            shape.id,
            "the shape layer stays active while selecting pixels"
        );

        window.render_frame(cx);
        open_canvas_menu(window, (200, 150), (100.0, 75.0), cx);
        window.click("ctx-cut", cx);
        assert!(
            window.try_find("ctx-copy").is_some(),
            "a disabled Cut must leave the menu open"
        );
        window.click("ctx-copy", cx);
        assert!(
            content.read(cx).clipboard_for_test().is_none(),
            "Cut/Copy stay inert when the active layer has no bitmap"
        );
        assert!(
            content
                .read(cx)
                .state_for_test()
                .read(cx)
                .status_error
                .is_none(),
            "a disabled Cut/Copy must not surface a command error"
        );
        assert!(
            window.try_find("ctx-copy").is_some(),
            "disabled rows leave the menu open"
        );
        assert_eq!(
            content.read(cx).state_for_test().read(cx).layers.len(),
            2,
            "a disabled Cut must not remove the shape layer"
        );

        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.context_menu = None;
                state.open_menu = None;
            });
        });
        window.render_frame(cx);
        window.click("menus.edit", cx);
        window.render_frame(cx);
        window.click("menu-edit-copy", cx);
        assert!(
            content.read(cx).clipboard_for_test().is_none(),
            "the Edit menu applies the same bitmap gate as the context menu"
        );
        assert!(
            window.try_find("menu-edit-copy").is_some(),
            "a disabled Edit-menu Copy keeps the menu open"
        );
        content.update(cx, |app, cx| {
            app.state_for_test()
                .update(cx, |state, _| state.open_menu = None);
        });
        let background = rows
            .iter()
            .find(|row| row.name == "Background")
            .expect("the fixture Background row exists")
            .id;
        select_layer(&content, cx, background);
        window.render_frame(cx);
        open_canvas_menu(window, (200, 150), (100.0, 75.0), cx);
        window.click("ctx-copy", cx);
        assert!(
            content.read(cx).clipboard_for_test().is_some(),
            "Copy is enabled once the active layer owns pixels again"
        );
    })
    .expect("test window remains open");
}

/// Keyboard chords dispatch through the same enabled commands as
/// the menus; the native shortcut path used to bypass the disabled rows.
#[gpui_kit::test]
fn keyboard_cut_copy_paste_follow_the_menu_enablement(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(200, 150, cx).expect("blank document");
        });
        set_tool(&content, cx, ToolId::Selection, 1.0);
        window.render_frame(cx);
        drag_doc(window, (200, 150), (10.0, 10.0), (60.0, 60.0), cx);
        set_tool(&content, cx, ToolId::Shape, 1.0);
        window.render_frame(cx);
        drag_doc(window, (200, 150), (100.0, 10.0), (150.0, 50.0), cx);
        window.render_frame(cx);
        let layers_before = content.read(cx).state_for_test().read(cx).layers.len();

        window.press("ctrl-c", cx);
        assert!(
            content.read(cx).clipboard_for_test().is_none(),
            "Ctrl+C copies nothing without an active-layer bitmap"
        );
        assert!(
            content
                .read(cx)
                .state_for_test()
                .read(cx)
                .status_error
                .is_none(),
            "Ctrl+C stays silent like the disabled menu row"
        );
        window.press("ctrl-x", cx);
        assert!(
            content.read(cx).clipboard_for_test().is_none(),
            "Ctrl+X copies nothing without an active-layer bitmap"
        );
        assert_eq!(
            content.read(cx).state_for_test().read(cx).layers.len(),
            layers_before,
            "Ctrl+X removes nothing"
        );
        assert!(
            content
                .read(cx)
                .state_for_test()
                .read(cx)
                .status_error
                .is_none(),
            "Ctrl+X stays silent like the disabled menu row"
        );
        window.press("ctrl-v", cx);
        assert_eq!(
            content.read(cx).state_for_test().read(cx).layers.len(),
            layers_before,
            "Ctrl+V pastes nothing without a clipboard"
        );
        assert!(
            content
                .read(cx)
                .state_for_test()
                .read(cx)
                .status_error
                .is_none(),
            "Ctrl+V stays silent like the disabled menu row"
        );

        let (rows, _) = layer_rows(&content, cx);
        let background = rows
            .iter()
            .find(|row| row.name == "Background")
            .expect("the fixture Background row exists")
            .id;
        select_layer(&content, cx, background);
        window.render_frame(cx);
        window.press("ctrl-c", cx);
        assert!(
            content.read(cx).clipboard_for_test().is_some(),
            "Ctrl+C copies once the active layer owns pixels"
        );
    })
    .expect("test window remains open");
}

/// The remaining chords with menu-side enablement must match the observable
/// observable behaviour: at the history boundary and without a selection the
/// command is a silent no-op, not an error in the status bar. The Selection
/// drag establishes canvas focus, the same route the other chord tests use.
#[gpui_kit::test]
fn keyboard_undo_redo_and_deselect_no_op_silently_at_their_boundaries(
    cx: &mut gpui_kit::TestAppContext,
) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(200, 150, cx).expect("blank document");
        });
        super::canvas_input::unlock_background_transform(&content, cx);
        set_tool(&content, cx, ToolId::Selection, 1.0);
        window.render_frame(cx);
        drag_doc(window, (200, 150), (10.0, 10.0), (60.0, 60.0), cx);
        assert!(
            content.read(cx).pixel_selection_present(),
            "the drag commits a selection and focuses the canvas"
        );

        // The enabled route still works.
        window.press("ctrl-d", cx);
        assert!(
            !content.read(cx).pixel_selection_present(),
            "Ctrl+D clears the committed selection"
        );
        assert!(
            content
                .read(cx)
                .state_for_test()
                .read(cx)
                .status_error
                .is_none(),
            "the enabled deselect is silent"
        );
        // Deselect without a selection.
        window.press("ctrl-d", cx);
        assert!(
            content
                .read(cx)
                .state_for_test()
                .read(cx)
                .status_error
                .is_none(),
            "deselect without a selection stays silent"
        );

        content.update(cx, |app, cx| {
            app.nudge_selected_layer(10.0, 0.0, cx).expect("nudge");
        });
        window.render_frame(cx);
        let nudged = content
            .read(cx)
            .selected_transform_for_test(cx)
            .expect("selected layer");
        window.press("ctrl-z", cx);
        window.render_frame(cx);
        let undone = content
            .read(cx)
            .selected_transform_for_test(cx)
            .expect("selected layer");
        assert!(
            (undone.0 - (nudged.0 - 10.0)).abs() < 1e-6,
            "Ctrl+Z undoes the nudge"
        );
        window.press("ctrl-shift-z", cx);
        window.render_frame(cx);
        let redone = content
            .read(cx)
            .selected_transform_for_test(cx)
            .expect("selected layer");
        assert!(
            (redone.0 - nudged.0).abs() < 1e-6,
            "Ctrl+Shift+Z redoes the nudge"
        );
        // Redo again at the end of the history stream.
        window.press("ctrl-shift-z", cx);
        assert!(
            content
                .read(cx)
                .state_for_test()
                .read(cx)
                .status_error
                .is_none(),
            "redo at the history boundary stays silent"
        );
        let after = content
            .read(cx)
            .selected_transform_for_test(cx)
            .expect("selected layer");
        assert!(
            (after.0 - nudged.0).abs() < 1e-6,
            "the silent redo leaves the transform unchanged"
        );
    })
    .expect("test window remains open");
}

/// The live canvas menu uses the 210 px context shell: a row is
/// 208 px wide (210 minus the two 1 px borders) and 28 px tall, matching the
/// measured menu box (442,462 210x280) and its 28 px rows.
#[gpui_kit::test]
fn canvas_context_menu_uses_the_210px_shell(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(200, 150, cx).expect("blank document");
        });
        window.render_frame(cx);
        open_canvas_menu(window, (200, 150), (100.0, 75.0), cx);
        let size = window.find("ctx-cut").bounds().size;
        let width = f32::from(size.width);
        let height = f32::from(size.height);
        assert!(
            (width - 208.0).abs() <= 1.0,
            "context row width is {width}, expected 208 (210 minus borders)"
        );
        assert!(
            (height - 28.0).abs() <= 1.0,
            "context row height is {height}, expected 28 (measured row metric)"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn canvas_menu_row_set_matches_the_pinned_rows(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(200, 150, cx).expect("blank document");
        });
        window.render_frame(cx);
        open_canvas_menu(window, (200, 150), (100.0, 5.0), cx);
        for id in [
            "ctx-cut",
            "ctx-copy",
            "ctx-paste",
            "ctx-select-all",
            "ctx-deselect",
            "ctx-invert",
            "ctx-actual-size",
            "ctx-fit-canvas",
            "ctx-zoom-selection",
        ] {
            assert!(window.try_find(id).is_some(), "missing context row {id}");
        }
        for id in ["ctx-undo", "ctx-redo", "ctx-duplicate", "ctx-flatten"] {
            assert!(window.try_find(id).is_none(), "stale row {id}");
        }
    })
    .expect("test window remains open");
}

/// Performance evidence: right-click dispatch through the rendered frame
/// that mounts the menu, five alternating closed/open cycles.
#[gpui_kit::test]
fn canvas_menu_open_frame_latency(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(200, 150, cx).expect("blank document");
        });
        window.render_frame(cx);
        let mut samples = Vec::new();
        for _ in 0..5 {
            content.update(cx, |app, cx| {
                app.state_for_test()
                    .update(cx, |state, _| state.open_menu = None);
            });
            window.render_frame(cx);
            let (bounds, placement) = page(window, (200, 150));
            let position = window_point(bounds, placement, (200, 150), 100.0, 40.0);
            let start = std::time::Instant::now();
            let _ = window.dispatch_event(
                PlatformInput::MouseDown(MouseDownEvent {
                    button: MouseButton::Right,
                    position,
                    ..Default::default()
                }),
                cx,
            );
            window.render_frame(cx);
            samples.push(start.elapsed().as_secs_f64() * 1000.0);
            assert!(window.try_find("ctx-paste").is_some(), "menu must mount");
        }
        let mut sorted = samples.clone();
        sorted.sort_by(|a, b| a.partial_cmp(b).unwrap());
        println!(
            "MENU_OPEN_MS samples={samples:?} p50={:.3} p95={:.3}",
            sorted[2], sorted[4]
        );
    })
    .expect("test window remains open");
}

/// Performance evidence: click on the menubar Edit item through the
/// rendered frame that mounts its menu, five alternating closed/open cycles.
#[gpui_kit::test]
fn edit_menu_open_frame_latency(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(200, 150, cx).expect("blank document");
        });
        window.render_frame(cx);
        let mut samples = Vec::new();
        for _ in 0..9 {
            content.update(cx, |app, cx| {
                app.state_for_test()
                    .update(cx, |state, _| state.open_menu = None);
            });
            window.render_frame(cx);
            let position = window.find("menus.edit").bounds().center();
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
                window.try_find("menu-edit-undo").is_some(),
                "the Edit menu must mount"
            );
        }
        let mut sorted = samples.clone();
        sorted.sort_by(|a, b| a.partial_cmp(b).unwrap());
        println!(
            "EDIT_MENU_OPEN_MS samples={samples:?} p50={:.3} p95={:.3}",
            sorted[4], sorted[8]
        );
    })
    .expect("test window remains open");
}

/// The Move bar's numeric fields keep pinned widths: 82 px
/// for X/Y and 58 px for rotation, rather than being squeezed by the
/// flex row.
#[gpui_kit::test]
fn move_field_widths_match_the_pinned_px(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(200, 150, cx).expect("blank document");
        });
        set_tool(&content, cx, crate::state::ToolId::Move, 1.0);
        window.render_frame(cx);
        for (id, expected) in [("num-x", 82.0), ("num-y", 82.0), ("num-r", 72.0)] {
            let width = window
                .try_find(id)
                .unwrap_or_else(|| panic!("{id} mounts in the Move bar"))
                .bounds()
                .size
                .width;
            assert!(
                (f32::from(width) - expected).abs() < 0.5,
                "{id} is {width}, expected {expected}"
            );
        }
    })
    .expect("test window remains open");
}

/// The File menu's recent-project rows are live actions, not labels: the row's
/// id, its ordering, the click that re-opens the file and the menu closing with
/// its rows are all asserted in one mounted frame. The recorded project's tab
/// is closed first, so the click has a job that nothing else in the frame does:
/// with `open_recent_path` neutered the active tab stays where it was and this
/// fails on the re-open assertion below.
#[gpui_kit::test]
fn file_menu_recent_row_opens_the_recorded_project(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            super::documents::open_second_document(app, cx, &directory);
            assert_eq!(
                app.active_tab_id_for_test().as_deref(),
                Some("multi-doc"),
                "the recent row points at the project just opened"
            );
            assert!(
                app.close_document_tab("multi-doc", cx),
                "the recorded project is clean, so closing it asks nothing"
            );
            assert_eq!(
                app.active_tab_id_for_test().as_deref(),
                Some("bounded-raster-doc"),
                "the first project is the one left active"
            );
            app.state_for_test().update(cx, |state, _| {
                state.open_menu = Some(crate::state::MenuId::File)
            });
        });
        window.render_frame(cx);
        assert!(
            window.try_find("recent-file-0").is_some(),
            "the File menu lists the recorded project"
        );
        window.click("recent-file-0", cx);
        window.render_frame(cx);
        content.update(cx, |app, cx| {
            let state = app.state_for_test().read(cx);
            assert!(
                state.open_menu.is_none(),
                "the recent row closes the File menu"
            );
        });
        assert!(
            window.try_find("recent-file-0").is_none(),
            "the closed File menu unmounts its rows"
        );
    })
    .expect("test window remains open");

    cx.run_until_parked();

    cx.update_window(window.into(), |_, _window, cx| {
        content.update(cx, |app, cx| {
            assert_eq!(
                app.active_tab_id_for_test().as_deref(),
                Some("multi-doc"),
                "the recent row re-opens the recorded project"
            );
            assert_eq!(
                app.state_for_test().read(cx).loading,
                None,
                "the loading overlay clears after the install"
            );
        });
    })
    .expect("test window remains open");
}

/// Native menubar switching: with a menu open, hovering a neighboring
/// trigger swaps the popup without a click. Hovering a trigger while no
/// menu is open does not open one.
#[gpui_kit::test]
fn hovering_a_neighboring_title_bar_menu_switches_the_open_menu(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(200, 150, cx).expect("blank document");
        });
        window.render_frame(cx);
        window.hover("menus.edit", cx);
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).state_for_test().read(cx).open_menu,
            None,
            "hover alone does not open a menu"
        );
        window.click("menus.file", cx);
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).state_for_test().read(cx).open_menu,
            Some(crate::state::MenuId::File),
            "clicking File opens the File menu"
        );
        window.hover("menus.edit", cx);
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).state_for_test().read(cx).open_menu,
            Some(crate::state::MenuId::Edit),
            "hovering Edit while File is open switches to Edit"
        );
        assert!(
            window.try_find("menu-edit-popup").is_some(),
            "the Edit popup mounts on hover"
        );
        assert!(
            window.try_find("menu-file-popup").is_none(),
            "the File popup unmounts on hover"
        );
    })
    .expect("test window remains open");
}

/// Clicking the open menu's own trigger again closes it. Regression: the
/// click-away overlay and the trigger both fired, so the overlay closed and
/// the trigger reopened in the same dispatch and the menu never closed.
#[gpui_kit::test]
fn clicking_the_open_menu_trigger_again_closes_it(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(200, 150, cx).expect("blank document");
        });
        window.render_frame(cx);
        window.click("menus.file", cx);
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).state_for_test().read(cx).open_menu,
            Some(crate::state::MenuId::File),
            "clicking File opens the File menu"
        );
        window.click("menus.file", cx);
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).state_for_test().read(cx).open_menu,
            None,
            "clicking the File trigger again closes the menu"
        );
        assert!(
            window.try_find("menu-file-popup").is_none(),
            "the File popup unmounts after the second click"
        );
    })
    .expect("test window remains open");
}

/// Clicking the popup shell itself is consumed by the menu, not passed to
/// the frame behind it and not treated as an outside-click dismissal.
#[gpui_kit::test]
fn clicking_the_menu_shell_does_not_close_or_pass_through(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(200, 150, cx).expect("blank document");
        });
        window.render_frame(cx);
        window.click("menus.file", cx);
        window.render_frame(cx);
        let bounds = window.find("menu-file-popup").bounds();
        let position = gpui_kit::point(
            bounds.origin.x + gpui_kit::px(2.0),
            bounds.origin.y + gpui_kit::px(2.0),
        );
        let _ = window.dispatch_event(
            PlatformInput::MouseDown(MouseDownEvent {
                button: MouseButton::Left,
                position,
                ..Default::default()
            }),
            cx,
        );
        window.render_frame(cx);
        let _ = window.dispatch_event(
            PlatformInput::MouseUp(MouseUpEvent {
                button: MouseButton::Left,
                position,
                ..Default::default()
            }),
            cx,
        );
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).state_for_test().read(cx).open_menu,
            Some(crate::state::MenuId::File),
            "a press on the shell edge leaves the menu open"
        );
        assert!(
            window.try_find("menu-file-popup").is_some(),
            "the popup is still mounted"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn view_menu_wires_snap_targets_and_dock_layout(cx: &mut gpui_kit::TestAppContext) {
    use crate::state::RightDockLayout;

    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        let read = |content: &Entity<App>, cx: &gpui_kit::App| {
            let state = content.read(cx).state_for_test();
            let state = state.read(cx);
            (
                state.snap_to_layers,
                state.snap_to_canvas,
                state.right_dock_layout,
            )
        };
        assert_eq!(
            read(&content, cx),
            (true, true, RightDockLayout::SideBySide),
            "both snap target sets start on"
        );

        window.click("menus.view", cx);
        window.render_frame(cx);
        window.click("menu-view-snap-layers", cx);
        window.render_frame(cx);
        assert!(!read(&content, cx).0, "Snap to Layers toggles off");

        window.click("menus.view", cx);
        window.render_frame(cx);
        window.click("menu-view-snap-canvas", cx);
        window.render_frame(cx);
        assert!(!read(&content, cx).1, "Snap to Canvas toggles off");

        window.click("menus.view", cx);
        window.render_frame(cx);
        window.click("menu-view-dock-layout", cx);
        window.render_frame(cx);
        assert_eq!(read(&content, cx).2, RightDockLayout::Stacked);

        window.click("menus.view", cx);
        window.render_frame(cx);
        window.click("menu-view-dock-layout", cx);
        window.render_frame(cx);
        assert_eq!(read(&content, cx).2, RightDockLayout::SideBySide);
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn window_menu_rows_reach_the_window(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, _| {
            app.mark_active_document_dirty_for_test()
                .expect("active session accepts an edit");
        });
        window.render_frame(cx);
        window.click("menus.window", cx);
        window.render_frame(cx);
        assert!(
            window.try_find("menu-window-minimize").is_some(),
            "Minimize is a live row"
        );
        assert!(
            window.try_find("menu-window-maximize").is_some(),
            "Maximize / Restore is a live row"
        );
        window.click("menu-window-close", cx);
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).state_for_test().read(cx).active_dialog,
            Some(crate::state::DialogId::DirtyClose),
            "Close Window runs the title-bar close guard"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn every_menu_popup_aligns_under_its_trigger_in_each_locale(cx: &mut gpui_kit::TestAppContext) {
    use crate::i18n::Locale;

    struct RestoreLocale;
    impl Drop for RestoreLocale {
        fn drop(&mut self) {
            crate::i18n::set_locale(Locale::En);
        }
    }

    let _guard = crate::i18n::TEST_LOCALE_LOCK
        .lock()
        .expect("locale lock is not poisoned");
    let _restore = RestoreLocale;
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        for locale in [Locale::En, Locale::Id, Locale::Bjn] {
            content.update(cx, |app, cx| app.set_locale(locale, cx));
            window.render_frame(cx);
            window.click("menus.file", cx);
            window.render_frame(cx);
            let trigger = window.find("menus.file").bounds();
            let popup = window.find("menu-file-popup").bounds();
            let delta = f32::from(trigger.origin.x) - f32::from(popup.origin.x);
            assert!(
                delta.abs() < 0.5,
                "{locale:?}: popup x {} vs trigger x {}",
                f32::from(popup.origin.x),
                f32::from(trigger.origin.x)
            );
            window.click("menus.file", cx);
            window.render_frame(cx);
        }
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn locked_layer_refuses_inline_rename_via_f2(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.add_empty_layer(cx);
            let core_id = app
                .state_for_test()
                .read(cx)
                .layers
                .first()
                .and_then(|row| row.core_id.clone())
                .expect("added layer has core id");
            app.toggle_layer_locked(core_id, cx);
        });
        window.render_frame(cx);
        window.press("f2", cx);
        window.render_frame(cx);
        assert!(
            content
                .read(cx)
                .state_for_test()
                .read(cx)
                .rename_layer
                .is_none(),
            "locked non-background layers refuse inline rename"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn edit_menu_undo_undoes_inside_live_text_edit(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.select_canvas_tool(crate::state::ToolId::Text, cx);
        });
        window.render_frame(cx);
        let bounds = window.find("canvas-hitbox").bounds();
        let center = gpui_kit::point(
            bounds.origin.x + bounds.size.width * 0.5,
            bounds.origin.y + bounds.size.height * 0.5,
        );
        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseDown(gpui_kit::MouseDownEvent {
                button: gpui_kit::MouseButton::Left,
                position: center,
                ..Default::default()
            }),
            cx,
        );
        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseUp(gpui_kit::MouseUpEvent {
                button: gpui_kit::MouseButton::Left,
                position: center,
                ..Default::default()
            }),
            cx,
        );
        window.render_frame(cx);
        window.press("a", cx);
        window.press("b", cx);
        window.render_frame(cx);
        window.click("menus.edit", cx);
        window.render_frame(cx);
        window.click("menu-edit-undo", cx);
        window.render_frame(cx);
        let state = content.read(cx).state_for_test().read(cx);
        let draft = state
            .text_edit
            .as_ref()
            .expect("Edit > Undo keeps the active text edit open");
        assert_eq!(draft.content.as_str(), "a");
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn resize_canvas_updates_linked_dimension_live_when_aspect_locked(
    cx: &mut gpui_kit::TestAppContext,
) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.begin_resize_canvas(window, cx)
                .expect("resize dialog opens");
        });
        window.render_frame(cx);
        let initial = content
            .read(cx)
            .resize_fields_for_test(cx)
            .expect("resize fields mounted");
        let target_w = initial.0.parse::<u32>().expect("numeric width") * 2;
        let expected_h = (initial.1.parse::<u32>().expect("numeric height") * 2).to_string();
        for ch in target_w.to_string().chars() {
            window.press(&ch.to_string(), cx);
        }
        window.render_frame(cx);
        let updated = content
            .read(cx)
            .resize_fields_for_test(cx)
            .expect("resize fields remain mounted");
        assert_eq!(
            updated.1, expected_h,
            "linked height updates live while aspect lock is active"
        );
    })
    .expect("test window remains open");
}

#[test]
fn text_weights_cover_all_nine_css_levels() {
    assert_eq!(crate::app::tool_settings::TEXT_WEIGHTS.len(), 9);
    assert!(crate::app::tool_settings::TEXT_WEIGHTS.contains(&200.0));
    assert!(crate::app::tool_settings::TEXT_WEIGHTS.contains(&800.0));
    assert_eq!(crate::app::tool_settings::text_weight_index(400.0), 3);
}

#[gpui_kit::test]
fn gradient_status_tip_snaps_angle_when_shift_is_held(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.select_canvas_tool(crate::state::ToolId::Gradient, cx);
        });
        window.render_frame(cx);
        let bounds = window.find("canvas-hitbox").bounds();
        let start = gpui_kit::point(
            bounds.origin.x + bounds.size.width * 0.4,
            bounds.origin.y + bounds.size.height * 0.5,
        );
        let end = gpui_kit::point(start.x + gpui_kit::px(80.0), start.y + gpui_kit::px(8.0));
        let shift = gpui_kit::Modifiers {
            shift: true,
            ..Default::default()
        };
        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseDown(gpui_kit::MouseDownEvent {
                button: gpui_kit::MouseButton::Left,
                position: start,
                modifiers: shift,
                ..Default::default()
            }),
            cx,
        );
        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseMove(gpui_kit::MouseMoveEvent {
                pressed_button: Some(gpui_kit::MouseButton::Left),
                position: end,
                modifiers: shift,
            }),
            cx,
        );
        window.render_frame(cx);
        let tip = content.read(cx).status_tip(cx);
        assert!(
            tip.ends_with(" 0°") || tip.contains(" 0°"),
            "Shift-constrained gradient status tip should report 0°, got: {tip}"
        );
    })
    .expect("test window remains open");
}
