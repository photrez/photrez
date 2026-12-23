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
    session(content, cx).map(|field| (field.id, field.buffer))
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
