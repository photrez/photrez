//! The native tool cursors: custom glyphs for the bitmap tools, system cursors elsewhere.

use super::*;
#[cfg(windows)]
use crate::app::cursor::CURSOR_NOT_ALLOWED;
use crate::app::cursor::{
    CURSOR_CROSSHAIR, CURSOR_IBEAM, TOOL_BUCKET, TOOL_CLONE, TOOL_EYEDROPPER, TOOL_GRADIENT,
    TOOL_MOVE, take_tool_cursor_request_for_test,
};

fn hover_doc(
    window: &mut gpui_kit::Window,
    cx: &mut gpui_kit::App,
    bounds: gpui_kit::Bounds<gpui_kit::Pixels>,
    placement: (f32, f32, f32, f32),
    doc: (u32, u32),
    x: f32,
    y: f32,
) {
    let position = window_point(bounds, placement, doc, x, y);
    let _ = window.dispatch_event(
        PlatformInput::MouseMove(MouseMoveEvent {
            position,
            ..Default::default()
        }),
        cx,
    );
}

#[gpui_kit::test]
fn tool_cursors_follow_eyedropper_bucket_and_crop(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(400, 200, cx).expect("blank document");
        });
        window.render_frame(cx);
        let (bounds, placement) = page(window, (400, 200));

        let mut check = |tool: ToolId, expected: Option<u8>, x: f32, y: f32| {
            set_tool(&content, cx, tool, 1.0);
            window.render_frame(cx);
            let _ = take_tool_cursor_request_for_test();
            hover_doc(window, cx, bounds, placement, (400, 200), x, y);
            assert_eq!(
                take_tool_cursor_request_for_test(),
                Some(expected),
                "{tool:?} at ({x}, {y})"
            );
        };

        check(ToolId::Eyedropper, Some(TOOL_EYEDROPPER), 100.0, 50.0);
        check(ToolId::PaintBucket, Some(TOOL_BUCKET), 100.0, 50.0);
        check(ToolId::Crop, Some(CURSOR_CROSSHAIR), 200.0, 100.0);
        // Selection/Shape use a crosshair, Gradient its bitmap, Text an I-beam.
        check(ToolId::Selection, Some(CURSOR_CROSSHAIR), 100.0, 50.0);
        check(ToolId::Gradient, Some(TOOL_GRADIENT), 100.0, 50.0);
        check(ToolId::Shape, Some(CURSOR_CROSSHAIR), 100.0, 50.0);
        check(ToolId::Text, Some(CURSOR_IBEAM), 100.0, 50.0);
        check(ToolId::Move, Some(TOOL_MOVE), 100.0, 50.0);
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn a_locked_layer_releases_the_bucket_cursor(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(400, 200, cx).expect("blank document");
        });
        let core_id = content
            .read(cx)
            .selected_layer_for_cursor(cx)
            .expect("the fixture selects a layer")
            .1
            .id;
        content.update(cx, |app, cx| app.toggle_layer_locked(core_id, cx));
        set_tool(&content, cx, ToolId::PaintBucket, 1.0);
        window.render_frame(cx);
        let (bounds, placement) = page(window, (400, 200));
        let _ = take_tool_cursor_request_for_test();
        hover_doc(window, cx, bounds, placement, (400, 200), 100.0, 50.0);
        #[cfg(windows)]
        assert_eq!(
            take_tool_cursor_request_for_test(),
            Some(Some(CURSOR_NOT_ALLOWED)),
            "a locked layer keeps the not-allowed cursor"
        );
        // Other platforms have no native record for it and leave the fallback.
        #[cfg(not(windows))]
        assert_eq!(
            take_tool_cursor_request_for_test(),
            Some(None),
            "a locked layer keeps the platform fallback"
        );
    })
    .expect("test window remains open");
}

/// Desktop controls use the OS arrow cursor; the hand belongs to external
/// links only.
#[test]
fn desktop_controls_do_not_use_a_hand_cursor() {
    let chrome = include_str!("../../../views/dialogs/chrome.rs");
    let close_box = chrome
        .split("fn close_box()")
        .nth(1)
        .expect("close_box body")
        .split("\nfn ")
        .next()
        .expect("close_box only");
    assert!(
        !close_box.contains("PointingHand"),
        "the dialog close box is a desktop control"
    );
    let picker = include_str!("../../../views/color_picker.rs");
    let close = picker
        .split("\"color-picker-close\"")
        .nth(1)
        .expect("color picker close")
        .split(".on_click")
        .next()
        .expect("close chrome only");
    assert!(
        !close.contains("PointingHand"),
        "the color picker close is a desktop control"
    );
    let about = include_str!("../../../views/dialogs/about.rs");
    assert!(
        about.contains("cursor_pointer"),
        "external links keep the hand cursor"
    );
}

/// A quarter-turned frame reads its East handle as a vertical resize.
#[gpui_kit::test]
fn a_rotated_layer_turns_its_hover_handle_cursor(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::Move, 1.0);
        content.update(cx, |app, cx| {
            app.set_transform_field("prop-w", 20.0, cx)
                .expect("the fixture layer widens");
            app.set_transform_field("prop-h", 10.0, cx)
                .expect("the fixture layer grows");
            app.set_transform_field("num-r", 90.0, cx)
                .expect("the fixture layer rotates");
            app.state_for_test().update(cx, |state, _| {
                state.show_transform_controls = true;
            });
        });
        window.render_frame(cx);
        let (bounds, placement) = page(window, (2, 1));
        // The East edge midpoint of the 20x10 frame turned 90 degrees about its centre.
        hover_doc(window, cx, bounds, placement, (2, 1), 10.0, 15.0);
        assert_eq!(
            content.update(cx, |app, cx| app.canvas_cursor_policy(cx)),
            crate::input_policy::CursorPolicy::ResizeNs,
            "a quarter turn maps the east handle onto the vertical edge"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn alt_during_a_move_drag_requests_the_clone_cursor(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(400, 200, cx).expect("blank document");
        });
        unlock_background_transform(&content, cx);
        set_tool(&content, cx, ToolId::Move, 1.0);
        window.render_frame(cx);
        let (bounds, placement) = page(window, (400, 200));
        let start = window_point(bounds, placement, (400, 200), 100.0, 50.0);
        let moved = window_point(bounds, placement, (400, 200), 120.0, 60.0);
        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseDown(gpui_kit::MouseDownEvent {
                button: gpui_kit::MouseButton::Left,
                position: start,
                ..Default::default()
            }),
            cx,
        );
        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseMove(gpui_kit::MouseMoveEvent {
                position: moved,
                ..Default::default()
            }),
            cx,
        );
        let _ = take_tool_cursor_request_for_test();
        content.update(cx, |app, cx| {
            app.canvas_modifiers_changed(
                gpui_kit::Modifiers {
                    alt: true,
                    ..Default::default()
                },
                cx,
            );
        });
        assert_eq!(
            take_tool_cursor_request_for_test(),
            Some(Some(TOOL_CLONE)),
            "Alt during the drag asks for the clone cursor without a move"
        );
        content.update(cx, |app, cx| {
            app.canvas_modifiers_changed(gpui_kit::Modifiers::default(), cx);
        });
        #[cfg(windows)]
        assert_eq!(
            take_tool_cursor_request_for_test(),
            Some(Some(crate::app::cursor::TOOL_GRABBING)),
            "releasing Alt returns to the grab cursor"
        );
        #[cfg(not(windows))]
        assert_eq!(
            take_tool_cursor_request_for_test(),
            Some(None),
            "releasing Alt returns to the grab cursor"
        );
        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseUp(gpui_kit::MouseUpEvent {
                button: gpui_kit::MouseButton::Left,
                position: moved,
                ..Default::default()
            }),
            cx,
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn space_pan_requests_hand_cursors_and_handles_repeat_without_flicker(
    cx: &mut gpui_kit::TestAppContext,
) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(400, 200, cx).expect("blank document");
        });
        set_tool(&content, cx, ToolId::Brush, 20.0);
        window.render_frame(cx);
        let (bounds, placement) = page(window, (400, 200));
        let center = window_point(bounds, placement, (400, 200), 200.0, 100.0);
        hover_doc(window, cx, bounds, placement, (400, 200), 200.0, 100.0);
        let _ = take_tool_cursor_request_for_test();
        let _ = crate::app::cursor::take_brush_hidden_request_for_test();

        let _ = window.dispatch_event(
            PlatformInput::KeyDown(gpui_kit::KeyDownEvent {
                keystroke: gpui_kit::Keystroke::parse("space").expect("space"),
                is_held: false,
                prefer_character_input: false,
            }),
            cx,
        );
        assert_eq!(
            content.update(cx, |app, cx| app.canvas_cursor_policy(cx)),
            crate::input_policy::CursorPolicy::OpenHand
        );
        let open_hand = take_tool_cursor_request_for_test();
        #[cfg(windows)]
        assert!(
            matches!(open_hand, Some(Some(_))),
            "Windows Space pan must request a custom open-hand cursor, got {open_hand:?}"
        );
        #[cfg(not(windows))]
        let _ = open_hand;

        let _ = window.dispatch_event(
            PlatformInput::KeyDown(gpui_kit::KeyDownEvent {
                keystroke: gpui_kit::Keystroke::parse("space").expect("space"),
                is_held: true,
                prefer_character_input: false,
            }),
            cx,
        );
        assert_eq!(
            take_tool_cursor_request_for_test(),
            None,
            "held Space auto-repeat must not re-issue cursor transitions"
        );

        let _ = window.dispatch_event(
            PlatformInput::MouseDown(MouseDownEvent {
                button: MouseButton::Left,
                position: center,
                ..Default::default()
            }),
            cx,
        );
        assert_eq!(
            content.update(cx, |app, cx| app.canvas_cursor_policy(cx)),
            crate::input_policy::CursorPolicy::Grabbing
        );
        let grabbing = take_tool_cursor_request_for_test();
        #[cfg(windows)]
        {
            assert!(
                matches!(grabbing, Some(Some(_))),
                "Windows pan drag must request a custom grabbing cursor, got {grabbing:?}"
            );
            assert_ne!(
                grabbing, open_hand,
                "grabbing cursor must differ from open-hand cursor"
            );
        }
        #[cfg(not(windows))]
        let _ = grabbing;

        let _ = window.dispatch_event(
            PlatformInput::MouseUp(MouseUpEvent {
                button: MouseButton::Left,
                position: center,
                click_count: 1,
                ..Default::default()
            }),
            cx,
        );
        assert_eq!(
            content.update(cx, |app, cx| app.canvas_cursor_policy(cx)),
            crate::input_policy::CursorPolicy::OpenHand
        );
        #[cfg(windows)]
        assert_eq!(
            take_tool_cursor_request_for_test(),
            open_hand,
            "releasing pan drag while Space is held returns to open-hand"
        );

        let _ = window.dispatch_event(
            PlatformInput::KeyUp(gpui_kit::KeyUpEvent {
                keystroke: gpui_kit::Keystroke::parse("space").expect("space"),
            }),
            cx,
        );
        assert_eq!(
            content.update(cx, |app, cx| app.canvas_cursor_policy(cx)),
            crate::input_policy::CursorPolicy::SystemDefault
        );
        assert_eq!(
            crate::app::cursor::take_brush_hidden_request_for_test(),
            Some(true),
            "releasing Space over Brush re-hides the OS pointer for the brush ring"
        );

        let _ = window.dispatch_event(
            PlatformInput::KeyDown(gpui_kit::KeyDownEvent {
                keystroke: gpui_kit::Keystroke::parse("space").expect("space"),
                is_held: false,
                prefer_character_input: false,
            }),
            cx,
        );
        assert_eq!(
            content.update(cx, |app, cx| app.canvas_cursor_policy(cx)),
            crate::input_policy::CursorPolicy::OpenHand
        );
        content.update(cx, |app, cx| app.handle_window_deactivated(window, cx));
        assert_eq!(
            content.update(cx, |app, cx| app.canvas_cursor_policy(cx)),
            crate::input_policy::CursorPolicy::SystemDefault,
            "window deactivation must clear latched Space pan state"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn alt_over_brush_requests_eyedropper_cursor_without_mouse_move(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(400, 200, cx).expect("blank document");
        });
        set_tool(&content, cx, ToolId::Brush, 20.0);
        window.render_frame(cx);
        let (bounds, placement) = page(window, (400, 200));
        hover_doc(window, cx, bounds, placement, (400, 200), 200.0, 100.0);
        let _ = take_tool_cursor_request_for_test();
        let _ = crate::app::cursor::take_brush_hidden_request_for_test();

        content.update(cx, |app, cx| {
            app.canvas_modifiers_changed(
                gpui_kit::Modifiers {
                    alt: true,
                    ..Default::default()
                },
                cx,
            );
        });
        assert_eq!(
            take_tool_cursor_request_for_test(),
            Some(Some(TOOL_EYEDROPPER)),
            "holding Alt over Brush requests the Eyedropper cursor without moving the mouse"
        );

        content.update(cx, |app, cx| {
            app.canvas_modifiers_changed(gpui_kit::Modifiers::default(), cx);
        });
        assert_eq!(
            crate::app::cursor::take_brush_hidden_request_for_test(),
            Some(true),
            "releasing Alt over Brush restores the hidden brush pointer"
        );
    })
    .expect("test window remains open");
}
