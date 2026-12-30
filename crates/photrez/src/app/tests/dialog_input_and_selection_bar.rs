use super::canvas_input::set_tool;
use super::*;
use crate::state::{NewDocField, SelectionShape, ToolId};
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{
    ActiveCursor, CursorStyle, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    PlatformInput, Point, point, px,
};

fn click_window_point(
    window: &mut gpui_kit::Window,
    position: Point<gpui_kit::Pixels>,
    cx: &mut gpui_kit::App,
) {
    let _ = window.dispatch_event(
        PlatformInput::MouseDown(MouseDownEvent {
            button: MouseButton::Left,
            position,
            click_count: 1,
            ..Default::default()
        }),
        cx,
    );
    let _ = window.dispatch_event(
        PlatformInput::MouseUp(MouseUpEvent {
            button: MouseButton::Left,
            position,
            click_count: 1,
            ..Default::default()
        }),
        cx,
    );
    window.render_frame(cx);
}

fn enable_cursor_window(
    cx: &mut gpui_kit::TestAppContext,
    window: gpui_kit::WindowHandle<gpui_kit::base::Root>,
) {
    cx.update_window(window.into(), |_, window, _| {
        window.activate_window();
    })
    .expect("test window remains open");
    cx.run_until_parked();
    cx.simulate_window_hover(window.into(), true);
}

fn hover_element(window: &mut gpui_kit::Window, id: &'static str, cx: &mut gpui_kit::App) {
    let position = window.find(id).bounds().center();
    let _ = window.dispatch_event(
        PlatformInput::MouseMove(MouseMoveEvent {
            position,
            ..Default::default()
        }),
        cx,
    );
    window.render_frame(cx);
}

#[gpui_kit::test]
fn new_document_outside_click_commits_blurs_and_keeps_in_field_caret_active(
    cx: &mut gpui_kit::TestAppContext,
) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| app.open_new_document(cx));
        window.render_frame(cx);

        window.click("new-doc-width", cx);
        window.render_frame(cx);
        for key in ["1", "9", "2", "0"] {
            window.press(key, cx);
        }
        window.render_frame(cx);

        let width_bounds = window.find("new-doc-width").bounds();
        click_window_point(window, width_bounds.center(), cx);
        let form = content
            .read(cx)
            .new_document_form_for_test(cx)
            .expect("new document session open");
        assert_eq!(
            form.field,
            Some(NewDocField::Width),
            "clicking inside Width keeps the field active for caret placement"
        );

        let shell = window.find("new-doc-shell").bounds();
        let blank_point = point(shell.origin.x + px(700.0), shell.origin.y + px(380.0));
        click_window_point(window, blank_point, cx);
        let form = content
            .read(cx)
            .new_document_form_for_test(cx)
            .expect("new document session remains open");
        assert_eq!(
            form.field, None,
            "clicking blank New Document space blurs the active text field"
        );
        assert_eq!(
            form.width_px, 1920,
            "blurring Width commits the typed pixel value"
        );

        window.press("9", cx);
        window.render_frame(cx);
        let form = content
            .read(cx)
            .new_document_form_for_test(cx)
            .expect("new document session remains open");
        assert_eq!(
            form.width_text.as_str(),
            "1920",
            "typing after blur does not edit the blurred Width field"
        );

        window.press("escape", cx);
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).state_for_test().read(cx).active_dialog,
            None,
            "Escape still closes New Document after blurring a field"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn resize_canvas_outside_click_commits_restores_empty_and_preserves_keyboard_flow(
    cx: &mut gpui_kit::TestAppContext,
) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(200, 100, cx).expect("blank document");
            app.begin_resize_canvas(window, cx)
                .expect("resize dialog opens");
        });
        window.render_frame(cx);

        for key in ["8", "0", "0"] {
            window.press(key, cx);
        }
        window.render_frame(cx);

        let dialog = window.find("dialog-resize-canvas").bounds();
        let blank_point = point(dialog.origin.x + px(24.0), dialog.origin.y + px(54.0));
        click_window_point(window, blank_point, cx);

        assert_eq!(
            content
                .read(cx)
                .state_for_test()
                .read(cx)
                .resize_canvas
                .as_ref()
                .and_then(|session| session.field),
            None,
            "outside click blurs the active Resize Canvas field"
        );
        assert_eq!(
            content.read(cx).resize_fields_for_test(cx),
            Some(("800".to_string(), "400".to_string())),
            "outside click commits width and keeps linked height synced"
        );

        window.press("9", cx);
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).resize_fields_for_test(cx),
            Some(("800".to_string(), "400".to_string())),
            "typing after blur does not mutate the blurred width field"
        );

        window.click("resize-width", cx);
        window.render_frame(cx);
        window.press("backspace", cx);
        window.render_frame(cx);
        click_window_point(window, blank_point, cx);
        assert_eq!(
            content.read(cx).resize_fields_for_test(cx),
            Some(("800".to_string(), "400".to_string())),
            "blurring an empty field restores the previous committed pixel value"
        );

        let mut reached = false;
        for _ in 0..10 {
            window.press("tab", cx);
            window.render_frame(cx);
            if window.find("resize-width").focused() == Some(true) {
                reached = true;
                break;
            }
        }
        assert!(reached, "Tab re-enters resize-width after blur");
        for key in ["6", "0", "0"] {
            window.press(key, cx);
        }
        window.render_frame(cx);
        click_window_point(window, blank_point, cx);
        assert_eq!(
            content.read(cx).resize_fields_for_test(cx),
            Some(("600".to_string(), "300".to_string())),
            "Tab re-entry edits width and syncs height"
        );

        window.press("enter", cx);
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).active_document_dims_for_test(),
            Some((600, 300)),
            "Enter still applies Resize Canvas while fields are blurred"
        );

        content.update(cx, |app, cx| {
            app.begin_resize_canvas(window, cx)
                .expect("resize dialog reopens");
        });
        window.render_frame(cx);
        click_window_point(window, blank_point, cx);
        window.press("escape", cx);
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).state_for_test().read(cx).active_dialog,
            None,
            "Escape still cancels Resize Canvas while fields are blurred"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn resize_canvas_blurring_unedited_linked_field_preserves_last_edited_dimension(
    cx: &mut gpui_kit::TestAppContext,
) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(4000, 100, cx).expect("wide document");
            app.begin_resize_canvas(window, cx)
                .expect("resize dialog opens");
        });
        window.render_frame(cx);

        for key in ["1", "0", "0"] {
            window.press(key, cx);
        }
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).resize_fields_for_test(cx),
            Some(("100".to_string(), "3".to_string()))
        );

        window.click("resize-height", cx);
        window.render_frame(cx);
        window.click("resize-confirm", cx);
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).active_document_dims_for_test(),
            Some((100, 3)),
            "blurring an unedited linked height field preserves the typed width 100x3"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn color_picker_outside_click_commits_hex_restores_invalid_and_keeps_keyboard_flow(
    cx: &mut gpui_kit::TestAppContext,
) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        window.click("fg-swatch", cx);
        window.render_frame(cx);

        window.input("00FF00", cx);
        window.render_frame(cx);
        let picker = window.find("color-picker").bounds();
        let blank_point = point(picker.origin.x + px(6.0), picker.origin.y + px(100.0));
        click_window_point(window, blank_point, cx);

        {
            let state = content.read(cx).state_for_test().read(cx);
            assert_eq!(
                state.fg_color,
                [0, 255, 0, 255],
                "blurring Hex applies the valid typed colour to live preview"
            );
            let session = state.color_picker.as_ref().expect("picker stays open");
            assert_eq!(
                session.active_field, None,
                "outside click clears Color Picker active_field"
            );
            assert_eq!(session.hex.as_str(), "#00FF00");
        }

        window.press("f", cx);
        window.render_frame(cx);
        assert_eq!(
            content
                .read(cx)
                .state_for_test()
                .read(cx)
                .color_picker
                .as_ref()
                .expect("picker open")
                .hex
                .as_str(),
            "#00FF00",
            "typing after blur does not edit Hex"
        );

        window.click("color-picker-hex", cx);
        window.render_frame(cx);
        window.input("12", cx);
        window.render_frame(cx);
        let hex_bounds = window.find("color-picker-hex").bounds();
        let hex_padding_point = point(hex_bounds.origin.x + px(3.0), hex_bounds.center().y);
        click_window_point(window, hex_padding_point, cx);
        assert_eq!(
            content
                .read(cx)
                .state_for_test()
                .read(cx)
                .color_picker
                .as_ref()
                .expect("picker open")
                .hex
                .as_str(),
            "12",
            "clicking inside color-picker-hex horizontal padding preserves the incomplete draft"
        );
        click_window_point(window, blank_point, cx);
        assert_eq!(
            content
                .read(cx)
                .state_for_test()
                .read(cx)
                .color_picker
                .as_ref()
                .expect("picker open")
                .hex
                .as_str(),
            "#00FF00",
            "blurring invalid Hex restores the last valid colour"
        );

        window.click_at(
            "color-picker-sv",
            Point {
                x: px(100.0),
                y: px(100.0),
            },
            cx,
        );
        window.render_frame(cx);
        let sv_hex = content
            .read(cx)
            .state_for_test()
            .read(cx)
            .color_picker
            .as_ref()
            .expect("picker open")
            .hex
            .as_str()
            .to_string();
        window.press("a", cx);
        window.render_frame(cx);
        assert_eq!(
            content
                .read(cx)
                .state_for_test()
                .read(cx)
                .color_picker
                .as_ref()
                .expect("picker open")
                .hex
                .as_str(),
            sv_hex,
            "clicking SV surface leaves text fields blurred"
        );

        window.press("tab", cx);
        window.render_frame(cx);
        for key in ["2", "4", "0"] {
            window.press(key, cx);
        }
        window.render_frame(cx);
        assert_eq!(
            content
                .read(cx)
                .state_for_test()
                .read(cx)
                .color_picker
                .as_ref()
                .expect("picker open")
                .active_field,
            Some(crate::state::ColorPickerField::H),
            "Tab from blurred Color Picker activates ColorPickerField::H"
        );
        assert_eq!(
            content
                .read(cx)
                .state_for_test()
                .read(cx)
                .color_picker
                .as_ref()
                .expect("picker open")
                .channels[0]
                .as_str(),
            "240",
            "Tab from blurred Color Picker enters the H channel"
        );

        click_window_point(window, blank_point, cx);
        window.press("escape", cx);
        window.render_frame(cx);
        assert!(
            content
                .read(cx)
                .state_for_test()
                .read(cx)
                .color_picker
                .is_none(),
            "Escape still cancels Color Picker while blurred"
        );

        window.click("fg-swatch", cx);
        window.render_frame(cx);
        window.input("112233", cx);
        window.render_frame(cx);
        click_window_point(window, blank_point, cx);
        window.press("enter", cx);
        window.render_frame(cx);
        let state = content.read(cx).state_for_test().read(cx);
        assert!(
            state.color_picker.is_none(),
            "Enter still commits Color Picker while blurred"
        );
        assert_eq!(state.fg_color, [0x11, 0x22, 0x33, 255]);
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn print_dialog_outside_click_releases_field_focus_and_keeps_escape(
    cx: &mut gpui_kit::TestAppContext,
) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        super::print::open_print_dialog(&content, window, cx);
        window.click("print-copies", cx);
        window.render_frame(cx);
        window.press("3", cx);
        window.render_frame(cx);

        let body = window.find("print-body").bounds();
        let blank_point = point(body.origin.x + px(16.0), body.origin.y + px(16.0));
        click_window_point(window, blank_point, cx);

        {
            let state = content.read(cx).state_for_test().read(cx);
            assert!(
                state.num_field.is_none(),
                "clicking empty Print body commits and closes num_field"
            );
            assert_eq!(state.print.copies, 3, "typed copy count commits on blur");
        }
        assert_eq!(
            window.find("print-copies").focused(),
            Some(false),
            "focus must leave print-copies on outside click"
        );
        assert!(
            content.read(cx).dialog_focus.contains_focused(window, cx),
            "focus must remain within dialog_focus inside Print dialog"
        );

        // Committing via Enter also releases focus directly onto dialog_focus.
        window.click("print-copies", cx);
        window.render_frame(cx);
        window.press("4", cx);
        window.press("enter", cx);
        window.render_frame(cx);
        assert_eq!(content.read(cx).state_for_test().read(cx).print.copies, 4);
        assert_eq!(
            window.find("print-copies").focused(),
            Some(false),
            "focus must leave print-copies after Enter commit"
        );
        assert!(
            content.read(cx).dialog_focus.is_focused(window),
            "Enter commit must move focus directly onto dialog_focus"
        );

        window.click("print-copies", cx);
        window.render_frame(cx);
        window.press("5", cx);
        window.render_frame(cx);
        click_window_point(window, blank_point, cx);
        assert_eq!(content.read(cx).state_for_test().read(cx).print.copies, 5);

        window.press("escape", cx);
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).state_for_test().read(cx).active_dialog,
            None,
            "Escape closes Print dialog after blurring print-copies"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn idle_dialog_text_inputs_and_stroke_fields_show_ibeam_cursor(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    enable_cursor_window(cx, window);
    let test_cx = cx.clone();
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| app.open_new_document(cx));
        window.render_frame(cx);
        for id in ["new-doc-name", "new-doc-width", "new-doc-height"] {
            hover_element(window, id, cx);
            assert_eq!(
                test_cx.active_cursor(),
                ActiveCursor::System(CursorStyle::IBeam),
                "idle {id} must show IBeam cursor"
            );
        }
        for id in ["new-doc-unit", "new-doc-background"] {
            hover_element(window, id, cx);
            assert_ne!(
                test_cx.active_cursor(),
                ActiveCursor::System(CursorStyle::IBeam),
                "dropdown {id} must not show IBeam cursor"
            );
        }
        content.update(cx, |app, cx| app.close_new_document(cx));
        window.render_frame(cx);

        content.update(cx, |app, cx| {
            app.begin_resize_canvas(window, cx)
                .expect("resize dialog opens");
        });
        window.render_frame(cx);
        let dialog = window.find("dialog-resize-canvas").bounds();
        click_window_point(
            window,
            point(dialog.origin.x + px(24.0), dialog.origin.y + px(54.0)),
            cx,
        );
        for id in ["resize-width", "resize-height"] {
            hover_element(window, id, cx);
            assert_eq!(
                test_cx.active_cursor(),
                ActiveCursor::System(CursorStyle::IBeam),
                "idle {id} must show IBeam cursor"
            );
        }
        content.update(cx, |app, cx| app.cancel_resize_canvas(cx));
        window.render_frame(cx);

        super::print::open_print_dialog(&content, window, cx);
        hover_element(window, "print-copies", cx);
        assert_eq!(
            test_cx.active_cursor(),
            ActiveCursor::System(CursorStyle::IBeam),
            "idle print-copies must show IBeam cursor"
        );
        content.update(cx, |app, cx| app.close_active_dialog(cx));
        window.render_frame(cx);

        set_tool(&content, cx, ToolId::Shape, 1.0);
        window.render_frame(cx);
        window.click("opt-shape-stroke", cx);
        window.render_frame(cx);
        hover_element(window, "opt-stroke-width", cx);
        assert_eq!(
            test_cx.active_cursor(),
            ActiveCursor::System(CursorStyle::IBeam),
            "idle opt-stroke-width must show IBeam cursor"
        );

        set_tool(&content, cx, ToolId::Text, 1.0);
        window.render_frame(cx);
        window.click("opt-text-stroke", cx);
        window.render_frame(cx);
        hover_element(window, "opt-text-stroke-width", cx);
        assert_eq!(
            test_cx.active_cursor(),
            ActiveCursor::System(CursorStyle::IBeam),
            "idle opt-text-stroke-width must show IBeam cursor"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn selection_option_bar_mounts_tool_pill_compact_shape_select_and_never_clips(
    cx: &mut gpui_kit::TestAppContext,
) {
    let directory = TestDirectory::new();
    for viewport in [1366.0, 1536.0] {
        let (window, content, _source) = mount_fixture_app_sized(cx, &directory, viewport);
        cx.update_window(window.into(), |_, window, cx| {
            set_tool(&content, cx, ToolId::Selection, 1.0);
            window.render_frame(cx);

            let pill = window
                .try_find("opt-select-pill")
                .expect("selection bar mounts leading Select tool pill");
            assert!(
                pill.visible(),
                "Select tool pill is visible at {viewport}px"
            );
            let dropdown = window.find("opt-select-shape");
            assert!(
                pill.bounds().origin.x + pill.bounds().size.width < dropdown.bounds().origin.x,
                "Select tool pill sits left of opt-select-shape at {viewport}px"
            );

            let bar = window.find("option-bar-root").bounds();
            let bar_right = bar.origin.x + bar.size.width;
            let row = window.find("option-bar-selection").bounds();
            let row_right = row.origin.x + row.size.width;

            for id in [
                "opt-select-pill",
                "opt-select-shape",
                "sel-x",
                "sel-y",
                "sel-w",
                "sel-h",
                "sel-r",
                "opt-sel-cut",
                "opt-sel-copy",
                "opt-sel-paste",
                "opt-sel-invert",
                "opt-sel-delete",
                "opt-sel-deselect",
            ] {
                let Some(el) = window.try_find(id) else {
                    continue;
                };
                let b = el.bounds();
                assert!(
                    b.origin.x + b.size.width <= row_right,
                    "{id} clips past option-bar-selection at {viewport}px: {b:?} > {row:?}"
                );
                assert!(
                    b.origin.x + b.size.width <= bar_right,
                    "{id} clips past option-bar-root at {viewport}px: {b:?} > {bar:?}"
                );
            }
            if let Some(more) = window.try_find("opt-more") {
                let b = more.bounds();
                assert!(
                    b.origin.x + b.size.width <= bar_right,
                    "opt-more clips past option-bar-root at {viewport}px: {b:?} > {bar:?}"
                );
            }

            window.click("opt-select-shape", cx);
            window.render_frame(cx);
            window.click("opt-select-shape-option-1", cx);
            window.render_frame(cx);
            assert_eq!(
                content.read(cx).state_for_test().read(cx).selection_shape,
                SelectionShape::Ellipse
            );
            window.click("opt-select-shape", cx);
            window.render_frame(cx);
            window.click("opt-select-shape-option-0", cx);
            window.render_frame(cx);
            assert_eq!(
                content.read(cx).state_for_test().read(cx).selection_shape,
                SelectionShape::Rect
            );
        })
        .expect("test window remains open");
    }
}
