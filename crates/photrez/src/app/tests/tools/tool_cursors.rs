use super::*;
use crate::app::cursor::{
    TOOL_BUCKET, TOOL_CLONE, TOOL_EYEDROPPER, TOOL_GRABBING, TOOL_GRADIENT, TOOL_MOVE,
    TOOL_OPEN_HAND,
};
use gpui_kit::{ActiveCursor, CursorStyle};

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
    cx.update_window(window.into(), |_, window, _| {
        assert!(window.is_window_active());
        assert!(window.is_window_hovered());
    })
    .expect("test window remains open");
}

fn tool_cursor(content: &Entity<App>, cx: &gpui_kit::App, index: u8) -> ActiveCursor {
    let registry = content
        .read(cx)
        .custom_cursors
        .expect("custom cursors register at startup");
    ActiveCursor::Custom(registry.tool_id(index).expect("valid tool cursor index"))
}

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
    enable_cursor_window(cx, window);
    let test_cx = cx.clone();
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(400, 200, cx).expect("blank document");
        });
        window.render_frame(cx);
        let (bounds, placement) = page(window, (400, 200));

        let eyedropper = tool_cursor(&content, cx, TOOL_EYEDROPPER);
        let bucket = tool_cursor(&content, cx, TOOL_BUCKET);
        let gradient = tool_cursor(&content, cx, TOOL_GRADIENT);
        let move_cursor = tool_cursor(&content, cx, TOOL_MOVE);

        let mut check = |tool: ToolId, expected: ActiveCursor, x: f32, y: f32| {
            set_tool(&content, cx, tool, 1.0);
            window.render_frame(cx);
            hover_doc(window, cx, bounds, placement, (400, 200), x, y);
            assert_eq!(test_cx.active_cursor(), expected, "{tool:?} at ({x}, {y})");
        };

        check(ToolId::Eyedropper, eyedropper, 100.0, 50.0);
        check(ToolId::PaintBucket, bucket, 100.0, 50.0);
        check(
            ToolId::Crop,
            ActiveCursor::System(CursorStyle::Crosshair),
            200.0,
            100.0,
        );
        check(
            ToolId::Selection,
            ActiveCursor::System(CursorStyle::Crosshair),
            100.0,
            50.0,
        );
        check(ToolId::Gradient, gradient, 100.0, 50.0);
        check(
            ToolId::Shape,
            ActiveCursor::System(CursorStyle::Crosshair),
            100.0,
            50.0,
        );
        check(
            ToolId::Text,
            ActiveCursor::System(CursorStyle::IBeam),
            100.0,
            50.0,
        );
        check(ToolId::Move, move_cursor, 100.0, 50.0);
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn a_locked_layer_releases_the_bucket_cursor(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    enable_cursor_window(cx, window);
    let test_cx = cx.clone();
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
        hover_doc(window, cx, bounds, placement, (400, 200), 100.0, 50.0);
        assert_eq!(
            test_cx.active_cursor(),
            ActiveCursor::System(CursorStyle::OperationNotAllowed),
            "a locked layer shows the not-allowed cursor across all platforms"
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
    enable_cursor_window(cx, window);
    let test_cx = cx.clone();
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
        hover_doc(window, cx, bounds, placement, (2, 1), 10.0, 15.0);
        assert_eq!(
            content.update(cx, |app, cx| app.canvas_cursor_policy(cx)),
            crate::input_policy::CursorPolicy::ResizeNs,
            "a quarter turn maps the east handle onto the vertical edge"
        );
        assert_eq!(
            test_cx.active_cursor(),
            ActiveCursor::System(CursorStyle::ResizeUpDown),
            "platform cursor matches the rotated vertical resize handle"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn alt_during_a_move_drag_requests_the_clone_cursor(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    enable_cursor_window(cx, window);
    let test_cx = cx.clone();
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(400, 200, cx).expect("blank document");
        });
        unlock_background_transform(&content, cx);
        set_tool(&content, cx, ToolId::Move, 1.0);
        window.render_frame(cx);
        let clone_cursor = tool_cursor(&content, cx, TOOL_CLONE);
        let grabbing_cursor = tool_cursor(&content, cx, TOOL_GRABBING);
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
        content.update(cx, |app, cx| {
            app.canvas_modifiers_changed(
                gpui_kit::Modifiers {
                    alt: true,
                    ..Default::default()
                },
                Some(window),
                cx,
            );
        });
        assert_eq!(
            test_cx.active_cursor(),
            clone_cursor,
            "Alt during the drag switches to the custom clone cursor without a mouse move"
        );
        content.update(cx, |app, cx| {
            app.canvas_modifiers_changed(gpui_kit::Modifiers::default(), Some(window), cx);
        });
        assert_eq!(
            test_cx.active_cursor(),
            grabbing_cursor,
            "releasing Alt returns immediately to the grabbing cursor"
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
    enable_cursor_window(cx, window);
    let test_cx = cx.clone();
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(400, 200, cx).expect("blank document");
        });
        set_tool(&content, cx, ToolId::Brush, 20.0);
        window.render_frame(cx);
        let open_hand = tool_cursor(&content, cx, TOOL_OPEN_HAND);
        let grabbing = tool_cursor(&content, cx, TOOL_GRABBING);
        let (bounds, placement) = page(window, (400, 200));
        let center = window_point(bounds, placement, (400, 200), 200.0, 100.0);
        hover_doc(window, cx, bounds, placement, (400, 200), 200.0, 100.0);
        assert_eq!(test_cx.active_cursor(), ActiveCursor::Hidden);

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
        assert_eq!(
            test_cx.active_cursor(),
            open_hand,
            "Space pan activates the custom open-hand cursor immediately"
        );

        let _ = window.dispatch_event(
            PlatformInput::KeyDown(gpui_kit::KeyDownEvent {
                keystroke: gpui_kit::Keystroke::parse("space").expect("space"),
                is_held: true,
                prefer_character_input: false,
            }),
            cx,
        );
        assert_eq!(
            test_cx.active_cursor(),
            open_hand,
            "held Space auto-repeat preserves open-hand without flicker"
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
        assert_eq!(
            test_cx.active_cursor(),
            grabbing,
            "pan drag activates the custom grabbing cursor"
        );
        assert_ne!(grabbing, open_hand);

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
        assert_eq!(
            test_cx.active_cursor(),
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
            test_cx.active_cursor(),
            ActiveCursor::Hidden,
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
        assert_eq!(test_cx.active_cursor(), open_hand);
        content.update(cx, |app, cx| app.handle_window_deactivated(window, cx));
        assert_eq!(
            content.update(cx, |app, cx| app.canvas_cursor_policy(cx)),
            crate::input_policy::CursorPolicy::SystemDefault,
            "window deactivation must clear latched Space pan state"
        );
        assert_eq!(
            test_cx.active_cursor(),
            ActiveCursor::System(CursorStyle::Arrow),
            "window deactivation restores the system arrow cursor"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn alt_over_brush_requests_eyedropper_cursor_without_mouse_move(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    enable_cursor_window(cx, window);
    let test_cx = cx.clone();
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(400, 200, cx).expect("blank document");
        });
        set_tool(&content, cx, ToolId::Brush, 20.0);
        window.render_frame(cx);
        let eyedropper = tool_cursor(&content, cx, TOOL_EYEDROPPER);
        let (bounds, placement) = page(window, (400, 200));
        hover_doc(window, cx, bounds, placement, (400, 200), 200.0, 100.0);
        assert_eq!(test_cx.active_cursor(), ActiveCursor::Hidden);

        content.update(cx, |app, cx| {
            app.canvas_modifiers_changed(
                gpui_kit::Modifiers {
                    alt: true,
                    ..Default::default()
                },
                Some(window),
                cx,
            );
        });
        assert_eq!(
            test_cx.active_cursor(),
            eyedropper,
            "holding Alt over Brush activates the Eyedropper cursor without moving the mouse"
        );

        content.update(cx, |app, cx| {
            app.canvas_modifiers_changed(gpui_kit::Modifiers::default(), Some(window), cx);
        });
        assert_eq!(
            test_cx.active_cursor(),
            ActiveCursor::Hidden,
            "releasing Alt over Brush restores the hidden brush pointer"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn open_menu_overrides_canvas_custom_cursor_and_closing_restores_it(
    cx: &mut gpui_kit::TestAppContext,
) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    enable_cursor_window(cx, window);
    let test_cx = cx.clone();
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(400, 200, cx).expect("blank document");
        });
        set_tool(&content, cx, ToolId::Eyedropper, 1.0);
        window.render_frame(cx);
        let eyedropper = tool_cursor(&content, cx, TOOL_EYEDROPPER);
        let (bounds, placement) = page(window, (400, 200));
        hover_doc(window, cx, bounds, placement, (400, 200), 100.0, 50.0);
        assert_eq!(test_cx.active_cursor(), eyedropper);

        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.open_menu = Some(crate::state::MenuId::File);
            });
        });
        window.render_frame(cx);
        assert_eq!(
            test_cx.active_cursor(),
            ActiveCursor::System(CursorStyle::Arrow),
            "an open menu overrides the underlying canvas custom cursor"
        );

        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.open_menu = None;
            });
        });
        window.render_frame(cx);
        assert_eq!(
            test_cx.active_cursor(),
            eyedropper,
            "closing the menu restores the canvas custom cursor without moving the mouse"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn captured_drag_outside_canvas_keeps_cursor_across_mid_drag_repaint(
    cx: &mut gpui_kit::TestAppContext,
) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    enable_cursor_window(cx, window);
    let test_cx = cx.clone();
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(400, 200, cx).expect("blank document");
        });
        unlock_background_transform(&content, cx);
        set_tool(&content, cx, ToolId::Move, 1.0);
        window.render_frame(cx);
        let grabbing = tool_cursor(&content, cx, TOOL_GRABBING);
        let (bounds, placement) = page(window, (400, 200));
        let start = window_point(bounds, placement, (400, 200), 100.0, 50.0);
        let outside_right = gpui_kit::point(
            bounds.origin.x + bounds.size.width + gpui_kit::px(60.0),
            bounds.origin.y + gpui_kit::px(80.0),
        );

        let _ = window.dispatch_event(
            PlatformInput::MouseDown(MouseDownEvent {
                button: MouseButton::Left,
                position: start,
                ..Default::default()
            }),
            cx,
        );
        let _ = window.dispatch_event(
            PlatformInput::MouseMove(MouseMoveEvent {
                position: outside_right,
                pressed_button: Some(MouseButton::Left),
                ..Default::default()
            }),
            cx,
        );
        assert_eq!(test_cx.active_cursor(), grabbing);

        window.render_frame(cx);
        assert_eq!(
            test_cx.active_cursor(),
            grabbing,
            "captured drag keeps its cursor over non-canvas regions after a repaint"
        );

        let _ = window.dispatch_event(
            PlatformInput::MouseUp(MouseUpEvent {
                button: MouseButton::Left,
                position: outside_right,
                click_count: 1,
                ..Default::default()
            }),
            cx,
        );
        assert_ne!(
            test_cx.active_cursor(),
            grabbing,
            "releasing capture outside the canvas yields the canvas drag cursor"
        );
    })
    .expect("test window remains open");
}
