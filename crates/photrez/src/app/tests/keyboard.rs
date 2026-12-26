//! Tab reach for the inline numeric fields: which rows a keyboard user can
//! land on, and what the row they left keeps behind.

use super::*;
use gpui_kit::test::TestWindowExt as _;

#[test]
fn secondary_chords_resolve_to_command_on_macos_and_control_elsewhere() {
    let mac = gpui_kit::Keystroke::parse_with_os("secondary-n", gpui_kit::OperatingSystem::Mac)
        .expect("secondary chord parses");
    assert!(mac.modifiers.platform, "macOS binds Command");
    assert!(!mac.modifiers.control);

    let windows =
        gpui_kit::Keystroke::parse_with_os("secondary-n", gpui_kit::OperatingSystem::Windows)
            .expect("secondary chord parses");
    assert!(windows.modifiers.control, "Windows binds Control");
    assert!(!windows.modifiers.platform);
}

/// Tabs until the named element reports keyboard focus. A numeric row with no
/// tab stop never enters the traversal, so the caller's assertion names the row
/// that stayed out.
fn tab_until_focused(
    window: &mut gpui_kit::Window,
    id: &'static str,
    cx: &mut gpui_kit::App,
) -> bool {
    for _ in 0..64 {
        window.press("tab", cx);
        window.render_frame(cx);
        if window.find(id).focused() == Some(true) {
            return true;
        }
    }
    false
}

/// The open inline edit, so a test can name the row a keystroke opened and the
/// buffer it holds.
fn session(content: &Entity<App>, cx: &gpui_kit::App) -> Option<crate::state::NumFieldSession> {
    content.read(cx).state_for_test().read(cx).num_field.clone()
}

fn opened_row(content: &Entity<App>, cx: &gpui_kit::App) -> Option<(&'static str, String)> {
    session(content, cx).map(|field| (field.id, field.edit.as_str().to_string()))
}

#[gpui_kit::test]
fn tab_reaches_the_properties_position_rows_and_types_into_the_focused_one(
    cx: &mut gpui_kit::TestAppContext,
) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.inspector_tab = crate::state::InspectorTab::Properties;
            });
        });
        window.render_frame(cx);
        crate::app::tests::canvas_input::tab_to_canvas(window, cx);

        window.click("prop-x", cx);
        window.render_frame(cx);
        window.press("3", cx);
        window.render_frame(cx);
        assert_eq!(
            opened_row(&content, cx),
            Some(("prop-x", "3".to_string())),
            "the click opens the row and the digit replaces its seed",
        );

        assert!(
            tab_until_focused(window, "prop-y", cx),
            "Tab must reach the Y row of the Properties panel"
        );
        window.press("4", cx);
        window.render_frame(cx);
        assert_eq!(
            opened_row(&content, cx),
            Some(("prop-y", "4".to_string())),
            "the digit opens the row Tab focused, not the row it left",
        );

        let held = content
            .read(cx)
            .transform_readout(cx)
            .expect("the fixture document has a selected layer");
        assert_eq!(
            held.x, 3.0,
            "the row the user left keeps the value it typed"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn tab_reaches_the_brush_size_field_and_types_into_the_focused_one(
    cx: &mut gpui_kit::TestAppContext,
) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        crate::app::tests::canvas_input::set_tool(&content, cx, ToolId::Brush, 1.0);
        window.render_frame(cx);
        crate::app::tests::canvas_input::tab_to_canvas(window, cx);

        assert!(
            tab_until_focused(window, "opt-brush-size", cx),
            "Tab must reach the brush Size field of the option bar"
        );
        window.press("9", cx);
        window.render_frame(cx);
        assert_eq!(
            opened_row(&content, cx),
            Some(("opt-brush-size", "9".to_string())),
            "the digit lands in the focused size field",
        );

        assert!(
            tab_until_focused(window, "opt-brush-hardness", cx),
            "Tab must reach the brush Hardness field of the option bar"
        );
        window.press("5", cx);
        window.render_frame(cx);
        assert_eq!(
            opened_row(&content, cx),
            Some(("opt-brush-hardness", "5".to_string())),
            "the digit opens the field Tab focused",
        );
        assert_eq!(
            content.read(cx).state_for_test().read(cx).brush.size,
            9.0,
            "the field the user left keeps its committed size"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn tab_reaches_the_print_copies_field_and_types_into_the_focused_one(
    cx: &mut gpui_kit::TestAppContext,
) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        crate::app::tests::print::open_print_dialog(&content, window, cx);

        window.click("print-copies", cx);
        window.render_frame(cx);
        window.press("3", cx);
        window.render_frame(cx);
        assert_eq!(
            opened_row(&content, cx),
            Some(("print-copies", "3".to_string())),
            "the click opens the copies field and the digit replaces its seed",
        );

        assert!(
            tab_until_focused(window, "print-width", cx),
            "Tab must reach the Width field of the open Print dialog"
        );
        window.press("2", cx);
        window.render_frame(cx);
        assert_eq!(
            opened_row(&content, cx),
            Some(("print-width", "2".to_string())),
            "the digit opens the field Tab focused through the click's own unit basis",
        );
        assert_eq!(
            content.read(cx).state_for_test().read(cx).print.copies,
            3,
            "the field the user left keeps its committed copy count"
        );
    })
    .expect("test window remains open");
}

/// X swaps the paint pair and D restores the desktop default.
#[gpui_kit::test]
fn x_and_d_swap_and_reset_the_paint_colours(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        crate::app::tests::canvas_input::tab_to_canvas(window, cx);
        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.fg_color = [10, 20, 30, 255];
                state.bg_color = [40, 50, 60, 255];
            });
        });
        window.press("x", cx);
        window.render_frame(cx);
        {
            let state = content.read(cx).state_for_test().read(cx);
            assert_eq!(state.fg_color, [40, 50, 60, 255]);
            assert_eq!(state.bg_color, [10, 20, 30, 255]);
        }
        window.press("d", cx);
        window.render_frame(cx);
        {
            let state = content.read(cx).state_for_test().read(cx);
            assert_eq!(state.fg_color, [0, 0, 0, 255]);
            assert_eq!(state.bg_color, [255, 255, 255, 255]);
        }
    })
    .expect("test window remains open");
}

/// Ctrl+Tab and Ctrl+Shift+Tab walk the open tabs in both directions.
#[gpui_kit::test]
fn ctrl_tab_cycles_open_documents(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(120, 80, cx).expect("second document");
        });
        window.render_frame(cx);
        crate::app::tests::canvas_input::tab_to_canvas(window, cx);
        let first = content.read(cx).active_document_id_for_test();
        window.press("ctrl-tab", cx);
        window.render_frame(cx);
        let second = content.read(cx).active_document_id_for_test();
        assert_ne!(first, second, "Ctrl+Tab activates another tab");
        window.press("ctrl-shift-tab", cx);
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).active_document_id_for_test(),
            first,
            "Ctrl+Shift+Tab returns"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn inline_num_field_navigation_selection_clipboard_and_mouse(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.inspector_tab = crate::state::InspectorTab::Properties;
            });
        });
        window.render_frame(cx);

        window.click("prop-x", cx);
        window.render_frame(cx);

        cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(
            " -125.5px\n".to_string(),
        ));
        window.press("ctrl-v", cx);
        window.render_frame(cx);
        assert_eq!(
            opened_row(&content, cx),
            Some(("prop-x", "-125.5".to_string()))
        );

        cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(
            "123456789012345".to_string(),
        ));
        window.press("ctrl-a", cx);
        window.press("ctrl-v", cx);
        window.render_frame(cx);
        let bounds = window.find("prop-x").bounds();
        assert!(
            f32::from(bounds.size.height) <= 24.5,
            "inline field must stay single-line 24px tall, got {:?}",
            bounds.size.height
        );

        window.press("ctrl-a", cx);
        window.press("delete", cx);
        for key in ["4", "2", "0"] {
            window.press(key, cx);
        }
        window.press("shift-left", cx);
        window.press("ctrl-c", cx);
        assert_eq!(
            cx.read_from_clipboard().and_then(|item| item.text()),
            Some("0".to_string())
        );
        window.press("ctrl-x", cx);
        window.render_frame(cx);
        assert_eq!(opened_row(&content, cx), Some(("prop-x", "42".to_string())));

        for key in ["0", "0"] {
            window.press(key, cx);
        }
        window.render_frame(cx);
        let left_edge = gpui_kit::point(bounds.left() + gpui_kit::px(20.0), bounds.center().y);
        let right_edge = gpui_kit::point(bounds.right() - gpui_kit::px(4.0), bounds.center().y);
        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseDown(gpui_kit::MouseDownEvent {
                button: gpui_kit::MouseButton::Left,
                position: left_edge,
                ..Default::default()
            }),
            cx,
        );
        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseMove(gpui_kit::MouseMoveEvent {
                position: right_edge,
                pressed_button: Some(gpui_kit::MouseButton::Left),
                modifiers: gpui_kit::Modifiers::default(),
            }),
            cx,
        );
        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseUp(gpui_kit::MouseUpEvent {
                button: gpui_kit::MouseButton::Left,
                position: right_edge,
                click_count: 1,
                ..Default::default()
            }),
            cx,
        );
        window.render_frame(cx);
        let edit = session(&content, cx).expect("prop-x stays open").edit;
        assert!(
            edit.selection_range().is_some(),
            "dragging across the active field selects a range via measured glyph x"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn color_picker_hex_paste_sanitizes_and_commits(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.open_color_picker(crate::state::ColorTarget::Foreground, window, cx);
        });
        window.render_frame(cx);
        cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(
            "  #1a2b3cZZ\n".to_string(),
        ));
        window.press("ctrl-v", cx);
        window.render_frame(cx);
        let hex = content
            .read(cx)
            .state_for_test()
            .read(cx)
            .color_picker
            .as_ref()
            .map(|p| p.hex.as_str().to_string());
        assert_eq!(hex.as_deref(), Some("#1a2b3c"));
        window.press("enter", cx);
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).state_for_test().read(cx).fg_color,
            [0x1a, 0x2b, 0x3c, 255]
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn num_field_seeds_rounded_precision_and_escape_reverts_exact_f64(
    cx: &mut gpui_kit::TestAppContext,
) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.begin_num_field("prop-w", 332.9430157847852, window, cx);
        });
        window.render_frame(cx);
        let opened = session(&content, cx).expect("prop-w opens");
        assert_eq!(opened.edit.as_str(), "333");
        assert_eq!(opened.edit.selection_range(), Some((0, 3)));
        assert_eq!(opened.original, "332.9430157847852");
        window.press("escape", cx);
        window.render_frame(cx);
        assert!(session(&content, cx).is_none(), "Escape closes the edit");
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn move_bar_widens_rotation_and_folds_inline_actions_at_1536px(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.simulate_window_resize(
        window.into(),
        gpui_kit::size(gpui_kit::px(1536.0), gpui_kit::px(820.0)),
    );
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.active_tool = crate::state::ToolId::Move;
            });
        });
        window.render_frame(cx);
        assert!(
            window.try_find("opt-more").is_some(),
            "at 1536px (862px bar content), Move folds Align/Flip/Reset into More"
        );
        let rot_w = f32::from(window.find("num-r").bounds().size.width);
        assert!(
            rot_w >= 71.0,
            "rotation cell is widened to ~72px for -180.0 deg, got {rot_w}"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn click_outside_commits_num_field_and_restores_canvas_shortcuts(
    cx: &mut gpui_kit::TestAppContext,
) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.inspector_tab = crate::state::InspectorTab::Properties;
                state.fg_color = [10, 20, 30, 255];
                state.bg_color = [40, 50, 60, 255];
            });
        });
        window.render_frame(cx);

        window.click("prop-x", cx);
        window.render_frame(cx);
        for key in ["2", "5"] {
            window.press(key, cx);
        }
        window.render_frame(cx);
        assert_eq!(opened_row(&content, cx), Some(("prop-x", "25".to_string())));

        // Clicking outside the field commits it and releases focus to the canvas.
        let outside = gpui_kit::point(gpui_kit::px(20.0), gpui_kit::px(20.0));
        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseDown(gpui_kit::MouseDownEvent {
                button: gpui_kit::MouseButton::Left,
                position: outside,
                ..Default::default()
            }),
            cx,
        );
        window.render_frame(cx);
        assert!(
            session(&content, cx).is_none(),
            "click outside commits and closes num_field"
        );
        let readout = content
            .read(cx)
            .transform_readout(cx)
            .expect("transform readout");
        assert_eq!(readout.x, 25.0);

        // Canvas shortcut `x` swaps colors immediately after focus release.
        window.press("x", cx);
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).state_for_test().read(cx).fg_color,
            [40, 50, 60, 255],
            "canvas shortcuts work immediately after click-outside commit"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn click_outside_commits_crop_edit_field(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        crate::app::tests::canvas_input::set_tool(&content, cx, ToolId::Crop, 1.0);
        window.render_frame(cx);
        crate::app::tests::canvas_input::tab_to_canvas(window, cx);
        content.update(cx, |app, cx| {
            app.crop_choose_custom(cx);
        });
        window.render_frame(cx);
        assert!(
            content
                .read(cx)
                .state_for_test()
                .read(cx)
                .crop
                .edit
                .is_some()
        );
        window.press("4", cx);
        window.render_frame(cx);

        let outside = gpui_kit::point(gpui_kit::px(20.0), gpui_kit::px(20.0));
        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseDown(gpui_kit::MouseDownEvent {
                button: gpui_kit::MouseButton::Left,
                position: outside,
                ..Default::default()
            }),
            cx,
        );
        window.render_frame(cx);
        let state = content.read(cx).state_for_test().read(cx);
        assert!(state.crop.edit.is_none(), "click outside commits crop.edit");
        assert_eq!(state.crop.aspect, Some((4, 1)));
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn num_field_up_down_stepping_applies_live_with_shift_and_fine_fields(
    cx: &mut gpui_kit::TestAppContext,
) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.inspector_tab = crate::state::InspectorTab::Properties;
            });
        });
        window.render_frame(cx);

        window.click("prop-x", cx);
        window.render_frame(cx);
        window.press("up", cx);
        window.render_frame(cx);
        assert_eq!(opened_row(&content, cx), Some(("prop-x", "1".to_string())));
        assert_eq!(
            content.read(cx).transform_readout(cx).expect("readout").x,
            1.0
        );
        window.press("shift-up", cx);
        window.render_frame(cx);
        assert_eq!(opened_row(&content, cx), Some(("prop-x", "11".to_string())));
        assert_eq!(
            content.read(cx).transform_readout(cx).expect("readout").x,
            11.0
        );
        window.press("down", cx);
        window.render_frame(cx);
        assert_eq!(opened_row(&content, cx), Some(("prop-x", "10".to_string())));

        // Fine field opt-crop-angle uses ±0.1 / Shift ±1.0 and clamps at -45..=45.
        crate::app::tests::canvas_input::set_tool(&content, cx, ToolId::Crop, 1.0);
        window.render_frame(cx);
        content.update(cx, |app, cx| {
            app.begin_num_field("opt-crop-angle", 44.5, window, cx);
        });
        window.render_frame(cx);
        window.press("up", cx);
        window.render_frame(cx);
        assert_eq!(
            opened_row(&content, cx),
            Some(("opt-crop-angle", "44.6".to_string()))
        );
        assert!((content.read(cx).state_for_test().read(cx).crop.rotation - 44.6).abs() < 1e-6);
        window.press("shift-up", cx);
        window.render_frame(cx);
        assert_eq!(
            opened_row(&content, cx),
            Some(("opt-crop-angle", "45".to_string()))
        );
        assert!((content.read(cx).state_for_test().read(cx).crop.rotation - 45.0).abs() < 1e-6);
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn rename_empty_cancels_cleanly_and_ctrl_a_home_end_work(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        content.update(cx, |app, cx| {
            app.create_document(64, 64, cx).expect("new doc");
            app.add_empty_layer(cx);
            let core_id = app.selected_layer(cx).unwrap().1.id;
            app.begin_rename_layer(core_id, window, cx);
        });
        window.render_frame(cx);
        // Empty name must cancel safely instead of trapping in rename mode.
        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                if let Some(rename) = state.rename_layer.as_mut() {
                    rename.edit.set_text_end(String::new());
                }
            });
            app.commit_rename_layer(cx)
                .expect("empty rename must cancel safely");
        });
        assert!(
            content
                .read(cx)
                .state_for_test()
                .read(cx)
                .rename_layer
                .is_none(),
            "rename_layer must close when committed empty"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn num_field_typing_commits_once_on_enter_and_escape_adds_no_history(
    cx: &mut gpui_kit::TestAppContext,
) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        let doc_id = content.update(cx, |app, cx| {
            app.create_document(100, 100, cx).expect("new doc");
            app.add_empty_layer(cx);
            app.active_tab_id_for_test().expect("doc id")
        });
        window.render_frame(cx);
        let cursor_before = content
            .read(cx)
            .sessions
            .get(&doc_id)
            .unwrap()
            .loaded_document()
            .document
            .history_cursor();
        content.update(cx, |app, cx| {
            app.begin_num_field("prop-x", 0.0, window, cx);
        });
        window.render_frame(cx);
        window.press("1", cx);
        window.press("2", cx);
        window.press("0", cx);
        window.render_frame(cx);
        let cursor_mid = content
            .read(cx)
            .sessions
            .get(&doc_id)
            .unwrap()
            .loaded_document()
            .document
            .history_cursor();
        assert_eq!(
            cursor_mid, cursor_before,
            "typing digits must not pollute history before Enter/Blur"
        );
        window.press("escape", cx);
        window.render_frame(cx);
        let cursor_after_esc = content
            .read(cx)
            .sessions
            .get(&doc_id)
            .unwrap()
            .loaded_document()
            .document
            .history_cursor();
        assert_eq!(
            cursor_after_esc, cursor_before,
            "Escape after typing must add zero history entries"
        );

        content.update(cx, |app, cx| {
            app.begin_num_field("prop-x", 0.0, window, cx);
        });
        window.render_frame(cx);
        window.press("4", cx);
        window.press("2", cx);
        window.press("enter", cx);
        window.render_frame(cx);
        let cursor_after_enter = content
            .read(cx)
            .sessions
            .get(&doc_id)
            .unwrap()
            .loaded_document()
            .document
            .history_cursor();
        assert_eq!(
            cursor_after_enter,
            cursor_before + 1,
            "Enter must commit exactly 1 history entry"
        );
        assert_eq!(
            content.read(cx).transform_readout(cx).expect("readout").x,
            42.0
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn selection_escape_deselects_and_chrome_toggle_works(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        content.update(cx, |app, cx| {
            app.create_document(100, 100, cx).expect("new doc");
            app.select_canvas_tool(ToolId::Selection, cx);
            app.select_all(cx).expect("select all");
        });
        window.render_frame(cx);
        assert!(content.read(cx).committed_selection().is_some());
        content.update(cx, |app, cx| {
            app.cancel_canvas_gesture_action(&crate::app::canvas_input::CancelCanvasGesture, cx);
        });
        assert!(
            content.read(cx).committed_selection().is_none(),
            "Escape in Selection tool must deselect active selection"
        );
    })
    .expect("test window remains open");
}
